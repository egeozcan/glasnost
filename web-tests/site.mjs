// The hosted site in a browser (docs/web.md, "Hosted site").
//
// Serves dist/site under a project subpath (/project/) and also serves a root
// preview server to test custom 404 recovery at both hosting bases, checking
// in Chromium that:
//   - landing, factions, battlefields, mods, docs, and 404 pages load cleanly with
//     zero console/page errors, zero broken images, zero horizontal overflow
//     (at 1440px, 390px, and 320px), zero "untested" wording, explicit local
//     Red Alert 2: Yuri's Revenge game-file support on landing/docs, strictly
//     Free Pack only content in factions/battlefields <main>, and all required
//     footer disclosures;
//   - deep links (#kiln, #superweapons), copied filtered URL round trips
//     (#kiln -> Choir -> Filter Arsenal -> Vehicles -> reload), target-aware
//     combat stats (Hits Ground Vigil shows 13 DPS, Air-Only Flak never claims
//     Strong vs Infantry / Weak vs Buildings), complete 33-entry tech tree,
//     exact warhead counter table, 15 WAV audio previews, smart search, mobile
//     filter input stability, and responsive viewport pagination all work;
//   - 404.html recovers accurately at both /missing/article and /project/missing/article;
//   - /play/ loads the free pack by itself, supports Game folder notice + mount,
//     caches archives on revisit, starts a skirmish, and handles missing WebGL.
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

const types = {
  ".html": "text/html; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".wasm": "application/wasm",
  ".json": "application/json",
  ".txt": "text/plain; charset=utf-8",
  ".png": "image/png",
  ".svg": "image/svg+xml",
  ".wav": "audio/wav",
  ".zip": "application/zip",
};
const requests = [];
const failed404 = [];
const makeServer = (prefix, { serveCustom404 = false, recordErrors = false } = {}) =>
  http.createServer((req, res) => {
    const parsed = new URL(req.url, "http://x");
    const pathname = decodeURIComponent(parsed.pathname);
    if (recordErrors) requests.push(pathname);
    if (!pathname.startsWith(prefix)) {
      if (serveCustom404) {
        res.writeHead(404, { "Content-Type": "text/html; charset=utf-8" });
        fs.createReadStream(path.join(dist, "404.html")).pipe(res);
        return;
      }
      if (recordErrors) failed404.push(pathname);
      res.writeHead(404).end();
      return;
    }
    const rel = pathname.slice(prefix.length);
    let file = path.join(dist, rel || "index.html");
    if (!file.startsWith(dist)) {
      res.writeHead(404).end();
      return;
    }
    if (fs.existsSync(file) && fs.statSync(file).isDirectory()) {
      if (!pathname.endsWith("/")) {
        res.writeHead(301, { Location: `${pathname}/${parsed.search}` }).end();
        return;
      }
      file = path.join(file, "index.html");
    }
    if (!fs.existsSync(file) || fs.statSync(file).isDirectory()) {
      if (serveCustom404 && !rel.endsWith("site.json")) {
        res.writeHead(404, { "Content-Type": "text/html; charset=utf-8" });
        fs.createReadStream(path.join(dist, "404.html")).pipe(res);
        return;
      }
      if (recordErrors && !rel.endsWith("site.json")) failed404.push(pathname);
      res.writeHead(404).end();
      return;
    }
    res.writeHead(200, { "Content-Type": types[path.extname(file)] ?? "application/octet-stream" });
    fs.createReadStream(file).pipe(res);
  });

const server = makeServer(base, { serveCustom404: false, recordErrors: true });
const subpath404Server = makeServer(base, { serveCustom404: true });
const root404Server = makeServer("/", { serveCustom404: true });
await Promise.all([
  new Promise((r) => server.listen(0, "127.0.0.1", r)),
  new Promise((r) => subpath404Server.listen(0, "127.0.0.1", r)),
  new Promise((r) => root404Server.listen(0, "127.0.0.1", r)),
]);
const origin = `http://127.0.0.1:${server.address().port}`;
const rootUrl = `${origin}${base}`;
const playUrl = `${origin}${base}play/?backend=webgl2&probe=1`;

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

const checkDisclosuresAndClean = async (page, label, { requireImages = true, freePackOnlyMain = false, expectYrSupport = false } = {}) => {
  const mainText = await page.locator("main").innerText();
  const fullText = `${await page.title()} ${await page.locator("body").innerText()}`;
  check(!/\buntested\b/i.test(fullText), `${label}: does not say "untested"`);
  if (freePackOnlyMain) {
    check(!/electronic arts|command & conquer|red alert|yuri/i.test(mainText), `${label}: main content is strictly Free Pack only`);
  }
  if (expectYrSupport) {
    check(/red alert 2/i.test(mainText) && /yuri.?s revenge/i.test(mainText), `${label}: mentions Red Alert 2: Yuri's Revenge game file support`);
  }
  const footer = await page.locator("footer.site-footer").innerText();
  check(/clean room/i.test(footer) && /not been certified by lawyers/i.test(footer), `${label}: footer mentions clean-room (not lawyer-certified)`);
  check(/no affiliation/i.test(footer) && /game studios/i.test(footer), `${label}: footer mentions lack of game studio affiliation`);
  check(/Free Pack and (?:the )?demo mods/i.test(footer), `${label}: footer credits the Free Pack and demo mods`);
  check(/llm agents/i.test(footer), `${label}: footer mentions mostly developed using LLM agents`);
  const imgs = await page.evaluate(async () => {
    const list = [...document.querySelectorAll("img")];
    for (const img of list) {
      img.loading = "eager";
      if (!img.complete) {
        await new Promise((res) => {
          img.addEventListener("load", res, { once: true });
          img.addEventListener("error", res, { once: true });
          setTimeout(res, 5000);
        });
      }
    }
    return list.map((img) => ({ src: img.getAttribute("src"), ok: img.complete && img.naturalWidth > 0 }));
  });
  const broken = imgs.filter((i) => !i.ok);
  check((!requireImages || imgs.length > 0) && broken.length === 0, `${label}: all ${imgs.length} images loaded (${broken.map((b) => b.src).join(", ")})`);
};

// The page's own address. page.url() is a copy that can lag behind an
// address the page has just changed.
const addressOf = (page) => page.evaluate(() => location.href);

// The battlefields page takes no input until it has its catalogue, which can
// be later than a quiet network.
const mapsListed = (page) => page.waitForFunction(() => document.querySelectorAll("#maps-grid .map-card").length > 0);

try {
  fs.mkdirSync(outDir, { recursive: true });
  const page = await browser.newPage({ viewport: size });
  page.on("console", (m) => {
    if (m.type() === "error" || m.type() === "warning") console.log(`[console.${m.type()}] ${m.text().split("\n")[0]}`);
  });
  page.on("pageerror", (e) => check(false, `page error: ${e.message}`));

  // 1. Landing page checks
  await page.goto(rootUrl, { waitUntil: "networkidle" });
  await checkDisclosuresAndClean(page, "landing", { expectYrSupport: true });
  check((await page.locator("footer [data-source-commit]").first().getAttribute("href"))?.endsWith(`/tree/${site.commit}`), "landing: source link names the commit");
  check((await page.locator("[data-spotlight-title]").innerText()) === "Temperate Clash", "landing: hero spotlight leads with battlefield art");
  check(await page.locator("[data-spotlight-voice]").isHidden(), "landing: voice button hidden on battlefield scene");
  await page.locator("[data-spotlight] [data-side='KI']").click();
  check((await page.locator("[data-spotlight-title]").innerText()) === "Anvil", "landing: hero spotlight switches factions");
  check(await page.locator("[data-spotlight-voice]").isVisible(), "landing: voice button shown on unit hero");
  check(/Live WebGL2 Skirmish/i.test(await page.locator("[data-scene-title]").innerText()), "landing: action showcase leads with live WebGL2 capture");
  await page.locator("[data-gameplay-showcase] [data-scene='urban']").click();
  check(/Urban Crystal Siege/i.test(await page.locator("[data-scene-title]").innerText()), "landing: gameplay showcase switches scenes");
  const playHref = await page.locator(".hero .hero-ctas a.btn-primary").getAttribute("href");
  check(playHref === "play/", `landing: primary Play CTA targets play/ (${playHref})`);
  const bfHref = await page.locator("header nav a", { hasText: "Battlefields" }).getAttribute("href");
  check(bfHref === "battlefields/", `landing: Battlefields nav targets dedicated page (${bfHref})`);
  await page.screenshot({ path: path.join(outDir, "site-landing.png") });

  check((await page.locator("header nav a", { hasText: "Mods" }).getAttribute("href")) === "mods/"
    && await page.locator("main a[href='mods/']").isVisible(), "landing: mod downloads and guide are discoverable");

  // 2. Factions Field Manual checks + deep links + URL round-trip + target-aware combat stats
  await page.goto(`${rootUrl}factions/#kiln`, { waitUntil: "networkidle" });
  await page.waitForFunction(() => document.querySelectorAll("#roster-grid .roster-card").length >= 25);
  const kilnScroll = await page.evaluate(() => ({
    y: window.scrollY,
    dossierTop: document.getElementById("dossiers")?.getBoundingClientRect().top ?? 9999,
    heading: document.querySelector("#dossier-panel h3")?.textContent ?? "",
  }));
  check(kilnScroll.heading === "Kiln Combine" && kilnScroll.dossierTop >= -40 && kilnScroll.dossierTop < 220, `factions: #kiln activates dossier and lands at #dossiers (top=${Math.round(kilnScroll.dossierTop)})`);

  // Dossier-only sharing regression test (Round 3 P1.1): #kiln -> Choir tab -> reload -> restores Choir at #dossiers
  await page.locator("#dossier-tabs [data-side='VC']").click();
  const dossierOnlyUrl = await addressOf(page);
  await page.goto(rootUrl, { waitUntil: "networkidle" });
  await page.goto(dossierOnlyUrl, { waitUntil: "networkidle" });
  await page.waitForFunction(() => document.querySelector("#dossier-panel h3")?.textContent === "Verdant Choir");
  const choirReload = await page.evaluate(() => ({
    heading: document.querySelector("#dossier-panel h3")?.textContent ?? "",
    dossierTop: document.getElementById("dossiers")?.getBoundingClientRect().top ?? 9999,
    hint: document.querySelector(".dossier-play-hint")?.textContent ?? "",
  }));
  check(
    dossierOnlyUrl.endsWith("/factions/#choir") &&
      choirReload.heading === "Verdant Choir" &&
      choirReload.dossierTop >= -40 &&
      choirReload.dossierTop < 220 &&
      /Lithe, Vesper, or Umbrel/i.test(choirReload.hint),
    `factions: dossier tab URL shares cleanly (${dossierOnlyUrl}) and names exact Skirmish countries`,
  );

  // Round-trip filtered URL test: Choir -> Filter Arsenal -> Vehicles -> reload
  await page.locator("[data-filter-this-side='VC']").click();
  await page.locator("#cat-filters [data-cat='vehicle']").click();
  const filteredUrl = await addressOf(page);
  const countBeforeReload = await page.locator("#roster-grid .roster-card").count();
  await page.goto(filteredUrl, { waitUntil: "networkidle" });
  await page.waitForFunction(() => document.querySelectorAll("#roster-grid .roster-card").length === 6);
  const afterReload = await page.evaluate(() => ({
    count: document.querySelectorAll("#roster-grid .roster-card").length,
    activeSide: document.querySelector("#side-filters .filter-pill.active")?.dataset.side,
    activeCat: document.querySelector("#cat-filters .filter-pill.active")?.dataset.cat,
  }));
  check(
    countBeforeReload === 6 && afterReload.count === 6 && afterReload.activeSide === "VC" && afterReload.activeCat === "vehicle",
    `factions: filtered URL round-trip preserves side=VC & cat=vehicle (${filteredUrl})`,
  );

  // Cross-page navigation directly into #superweapons
  await page.goto(rootUrl, { waitUntil: "networkidle" });
  await page.goto(`${rootUrl}factions/#superweapons`, { waitUntil: "networkidle" });
  await page.waitForFunction(() => document.querySelectorAll("#superweapons-grid article").length === 6);
  await page.waitForTimeout(100);
  const swTop = await page.evaluate(() => document.getElementById("superweapons")?.getBoundingClientRect().top ?? 9999);
  check(swTop >= -40 && swTop < 240, `factions: #superweapons lands accurately after dynamic render (top=${Math.round(swTop)})`);

  // Target-eligibility & air-only recommendation check (P1.4)
  await page.goto(`${rootUrl}factions/?unit=MEVIGIL`, { waitUntil: "networkidle" });
  await page.locator("#unit-dialog").waitFor({ state: "visible" });
  const vigilBoxes = await page.locator("#unit-dialog .weapon-box").allInnerTexts();
  const flakBox = vigilBoxes.find((t) => /Vigil Flak/i.test(t)) ?? "";
  check(
    /Vigil Pulse/i.test(vigilBoxes.join(" ")) &&
      /Aircraft \(Light\)/i.test(flakBox) &&
      !/Strong vs Infantry/i.test(flakBox) &&
      !/Weak vs Buildings/i.test(flakBox),
    "factions: ?unit=MEVIGIL shows both weapons and air-only Vigil Flak omits ground counter claims",
  );
  await page.locator("#dialog-close").click();
  await page.locator("#unit-dialog").waitFor({ state: "hidden" });

  await checkDisclosuresAndClean(page, "factions", { freePackOnlyMain: true });
  check((await page.locator("#tech-tree-grid .tech-node").count()) === 33, "factions: visual tech tree displays all 33 faction entries");
  const warheadText = await page.locator("#warhead-body").innerText();
  check(
    (await page.locator("#warhead-body tr").count()) === 11 &&
      /Electric Shock/i.test(warheadText) &&
      /102%/.test(warheadText) &&
      /BigBlast/i.test(warheadText) &&
      /Corrosive Bile/i.test(warheadText),
    "factions: armor & warhead counter table shows all 11 exact non-overlapping profiles",
  );

  // Hits Ground target filter uses ground DPS (Vigil = 13, NOT air-only 22)
  await page.locator("#target-filters [data-target='ground']").click();
  await page.fill("#roster-search", "Vigil");
  const vigilGroundCard = await page.locator("#roster-grid .roster-card").first().innerText();
  check(/Gnd DPS 13\b/i.test(vigilGroundCard), `factions: Hits Ground shows Vigil ground DPS 13 (not air-only 22)`);
  await page.locator("#roster-reset").click();

  // Anti-air accuracy: Dart Post must be Anti-Air Only, never Ground & Air
  await page.fill("#roster-search", "Dart Post");
  const dartText = await page.locator("#roster-grid .roster-card").first().innerText();
  check(/Anti-Air Only/i.test(dartText) && !/Ground & Air/i.test(dartText), "factions: Dart Post is strictly Anti-Air Only");

  // Normalized multi-word / synonym AA search
  await page.fill("#roster-search", "anti air");
  const aaNames = await page.locator("#roster-grid .roster-card h3").allInnerTexts();
  check(aaNames.length >= 15 && aaNames.includes("Arcbearer") && aaNames.includes("Vigil"), `factions: "anti air" finds AA units including Arcbearer & Vigil (${aaNames.length} found)`);

  // Filtering while scrolled far down brings results into view on desktop
  await page.locator("#roster-reset").click();
  await page.evaluate(() => window.scrollTo(0, 5200));
  await page.fill("#roster-search", "Cantor");
  await page.waitForTimeout(200);
  check((await page.locator("#roster-grid .roster-card").count()) === 1, "factions: roster search filters to The Cantor");
  const cantorTop = await page.locator("#roster-grid .roster-card").first().evaluate((el) => el.getBoundingClientRect().top);
  check(cantorTop >= 80 && cantorTop < 700, `factions: desktop filtering while scrolled keeps result in view (top=${Math.round(cantorTop)})`);
  await page.locator("#roster-grid .roster-card").first().click();
  await page.locator("#unit-dialog").waitFor({ state: "visible" });
  const dialogText = await page.locator("#unit-dialog").innerText();
  check(/Choir Hymn/i.test(dialogText) && /sing with me/i.test(dialogText) && /Play Voice Clip/i.test(dialogText), "factions: inspector shows weapons, voice clip button, and quotes");
  await page.locator("#dialog-close").click();
  await page.locator("#unit-dialog").waitFor({ state: "hidden" });
  await page.locator("#roster-reset").click();

  // Empty-result desktop search while scrolled deep still scrolls callout into view
  await page.locator("#roster-reset").click();
  await page.evaluate(() => window.scrollTo(0, 5200));
  await page.fill("#roster-search", "zeppelin");
  await page.waitForTimeout(150);
  const emptyRosterTop = await page.locator("#roster-grid .callout").first().evaluate((el) => el.getBoundingClientRect().top);
  check(emptyRosterTop >= 140 && emptyRosterTop < 600, `factions: empty desktop search scrolls message cleanly into view (top=${Math.round(emptyRosterTop)})`);
  await page.locator("#roster-reset").click();

  // Responsive matchMedia pagination check: shrinking desktop -> mobile collapses 102 -> 12
  await page.setViewportSize({ width: 390, height: 844 });
  await page.waitForTimeout(150);
  const mobileCollapsedCount = await page.locator("#roster-grid .roster-card").count();
  const mobileBadgeText = await page.locator("#roster-filter-badge").innerText();
  check(mobileCollapsedCount === 12 && /12\/102/.test(mobileBadgeText), `factions: responsive resize collapses to 12 cards with accurate badge (${mobileBadgeText})`);

  // Mobile search input stays visible while typing AND Show results leaves reopen toggle unobstructed
  await page.locator("#roster-filter-toggle").click();
  await page.locator("#roster-search").scrollIntoViewIfNeeded();
  const beforeInputY = await page.locator("#roster-search").evaluate((el) => el.getBoundingClientRect().top);
  await page.fill("#roster-search", "anvil");
  await page.waitForTimeout(150);
  const afterInputY = await page.locator("#roster-search").evaluate((el) => el.getBoundingClientRect().top);
  check(Math.abs(afterInputY - beforeInputY) < 40, `factions: mobile search preserves input position (${Math.round(beforeInputY)} -> ${Math.round(afterInputY)})`);
  await page.locator("#roster-mobile-apply").click();
  const toggleTopAfterApply = await page.locator("#roster-filter-toggle").evaluate((el) => el.getBoundingClientRect().top);
  check(
    !(await page.locator("#roster-filter-bar").evaluate((el) => el.classList.contains("open"))) && toggleTopAfterApply >= 64,
    `factions: mobile Show results closes drawer and keeps filter toggle below sticky header (top=${Math.round(toggleTopAfterApply)})`,
  );

  // 320px narrow mobile overflow + dossier caption non-clipping check on Factions
  await page.setViewportSize({ width: 320, height: 844 });
  await page.waitForTimeout(100);
  const narrowFactions = await page.evaluate(() => {
    const overflow = document.documentElement.scrollWidth > window.innerWidth;
    const clippedCaptions = [...document.querySelectorAll(".dossier-shot")].filter((fig) => {
      const cap = fig.querySelector("figcaption");
      if (!cap) return false;
      const fr = fig.getBoundingClientRect();
      const cr = cap.getBoundingClientRect();
      return cr.top < fr.top - 1 || cr.bottom > fr.bottom + 2 || cap.scrollWidth > cap.clientWidth + 2;
    }).length;
    return { overflow, clippedCaptions };
  });
  check(!narrowFactions.overflow && narrowFactions.clippedCaptions === 0, `factions: 320px zero overflow & zero clipped dossier captions (clipped=${narrowFactions.clippedCaptions})`);
  await page.setViewportSize(size);
  await page.screenshot({ path: path.join(outDir, "site-factions.png") });

  // 3. Dedicated Battlefields & Soundtrack page checks
  // Fresh 320px visit directly to battlefields/#soundtrack lands accurately
  await page.setViewportSize({ width: 320, height: 844 });
  await page.goto(`${rootUrl}battlefields/#soundtrack`, { waitUntil: "networkidle" });
  await mapsListed(page);
  await page.waitForTimeout(200);
  const st320Top = await page.evaluate(() => document.getElementById("soundtrack")?.getBoundingClientRect().top ?? 9999);
  check(st320Top >= -40 && st320Top < 220, `battlefields: 320px fresh #soundtrack lands directly on soundtrack (top=${Math.round(st320Top)})`);
  await page.setViewportSize(size);

  // Stale #soundtrack hash does NOT poison filtered map URLs
  await page.fill("#map-search", "weir");
  const mapFilteredUrl = await addressOf(page);
  await page.goto(rootUrl, { waitUntil: "networkidle" });
  await page.goto(mapFilteredUrl, { waitUntil: "networkidle" });
  await mapsListed(page);
  await page.waitForTimeout(150);
  const mapReloadTop = await page.evaluate(() => document.getElementById("atlas")?.getBoundingClientRect().top ?? 9999);
  check(
    mapFilteredUrl.includes("?q=weir#atlas") && mapReloadTop >= -40 && mapReloadTop < 240,
    `battlefields: filtered URL canonicalizes to #atlas (${mapFilteredUrl}) and restores at atlas (top=${Math.round(mapReloadTop)})`,
  );

  // Structured feature search ("oil pump") finds The Weir & other pump maps
  await page.locator("#map-reset").click();
  await page.fill("#map-search", "oil pump");
  const pumpMaps = await page.locator("#maps-grid .map-card h3").allInnerTexts();
  check(pumpMaps.some((t) => /The Weir/i.test(t)) && pumpMaps.length >= 10, `battlefields: "oil pump" finds The Weir and pump-bearing maps (${pumpMaps.length} found)`);

  // Empty desktop search while scrolled deep still scrolls callout into view
  await page.locator("#map-reset").click();
  await page.evaluate(() => window.scrollTo(0, 3200));
  await page.fill("#map-search", "zeppelin");
  await page.waitForTimeout(150);
  const emptyMapTop = await page.locator("#maps-grid .callout").first().evaluate((el) => el.getBoundingClientRect().top);
  check(emptyMapTop >= 140 && emptyMapTop < 600, `battlefields: empty desktop search scrolls message cleanly into view (top=${Math.round(emptyMapTop)})`);

  await page.goto(`${rootUrl}battlefields/?map=fpweir`, { waitUntil: "networkidle" });
  await page.locator("#map-dialog").waitFor({ state: "visible" });
  check(/The Weir/i.test(await page.locator("#map-dialog").innerText()), "battlefields: ?map=fpweir opens enlarged map dialog");
  await page.locator("#map-dialog-close").click();
  await page.locator("#map-dialog").waitFor({ state: "hidden" });
  await checkDisclosuresAndClean(page, "battlefields", { freePackOnlyMain: true });
  check((await page.locator("#maps-grid .map-card").count()) === 28, "battlefields: all 28 battlefields rendered");
  check((await page.locator("#soundtrack-body [data-track-audio]").count()) === 9, "battlefields: all 9 soundtrack previews rendered");

  // Mobile Battlefields search stability + Show results toggle visibility + 320px zero overflow
  await page.setViewportSize({ width: 390, height: 844 });
  await page.locator("#map-filter-toggle").click();
  await page.locator("#map-search").scrollIntoViewIfNeeded();
  const mapInBefore = await page.locator("#map-search").evaluate((el) => el.getBoundingClientRect().top);
  await page.fill("#map-search", "weir");
  await page.waitForTimeout(150);
  const mapInAfter = await page.locator("#map-search").evaluate((el) => el.getBoundingClientRect().top);
  check(Math.abs(mapInAfter - mapInBefore) < 40, `battlefields: mobile search preserves input position (${Math.round(mapInBefore)} -> ${Math.round(mapInAfter)})`);
  await page.locator("#map-mobile-apply").click();
  const mapToggleTop = await page.locator("#map-filter-toggle").evaluate((el) => el.getBoundingClientRect().top);
  check(mapToggleTop >= 64, `battlefields: mobile Show maps keeps filter toggle below sticky header (top=${Math.round(mapToggleTop)})`);
  await page.setViewportSize({ width: 320, height: 844 });
  const bfOverflow320 = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  check(!bfOverflow320, "battlefields: zero horizontal overflow at 320px width");
  await page.setViewportSize(size);

  // Verify every WAV preview referenced in catalog.json returns HTTP 200
  const audioCheck = await page.evaluate(async () => {
    const cat = await fetch(new URL("../assets/catalog.json", document.baseURI)).then((r) => r.json());
    const urls = [
      ...cat.units.filter((u) => u.voiceAudio).map((u) => `../assets/${u.voiceAudio}`),
      ...cat.soundtrack.map((t) => `../assets/${t.audio}`),
    ];
    const results = await Promise.all(
      urls.map(async (u) => {
        const r = await fetch(new URL(u, document.baseURI));
        return { u, ok: r.ok && Number(r.headers.get("content-length") || 1) > 0 };
      }),
    );
    return { total: urls.length, bad: results.filter((x) => !x.ok).map((x) => x.u) };
  });
  check(audioCheck.total === 15 && audioCheck.bad.length === 0, `audio: all ${audioCheck.total} voice & soundtrack WAV previews served (${audioCheck.bad.join(", ")})`);
  await page.screenshot({ path: path.join(outDir, "site-battlefields.png") });

  // 4. Docs page checks
  await page.goto(`${rootUrl}docs/`, { waitUntil: "networkidle" });
  await checkDisclosuresAndClean(page, "docs", { requireImages: false, expectYrSupport: true });
  const firstMatchText = await page.locator("#first-match").innerText();
  check(/Deploy Your Mobile Construction Vehicle/i.test(firstMatchText) && /Boiler House/i.test(firstMatchText), "docs: First 10 Minutes includes MCV deploy step & exact faction names");
  await page.fill("#docs-filter", "control groups");
  check(!(await page.locator("#controls").isHidden()), 'docs: searching "control groups" finds Controls section');
  await page.fill("#docs-filter", "Deathmatch");
  const visibleSections = await page.locator(".doc-section:not([hidden])").count();
  check(visibleSections >= 1 && visibleSections < 13, `docs: filter narrows sections (${visibleSections} shown)`);
  await page.locator("#docs-filter-clear").click();
  check((await page.locator("#docs-filter").inputValue()) === "", "docs: clear button resets filter");
  await page.screenshot({ path: path.join(outDir, "site-docs.png") });

  // Follow the public path under /project/. These are the files the game
  // will receive, including when a reader downloads with scripting disabled.
  await page.fill("#docs-filter", "mod factions");
  check(await page.locator("#mods").isVisible(), "docs: mod author instructions are searchable");
  await page.locator("#mods a[href='../mods/#agents']").click();
  await page.waitForURL(`${rootUrl}mods/#agents`);
  await page.waitForLoadState("networkidle");
  await checkDisclosuresAndClean(page, "mods", { freePackOnlyMain: true });
  const links = await page.locator("main [data-source-path]").evaluateAll((as) =>
    as.map((a) => ({ path: a.dataset.sourcePath, href: a.href })));
  check(links.length >= 5 && links.every((link) => {
    const view = link.path.endsWith("/") ? "tree" : "blob";
    return link.href === `https://github.com/egeozcan/glasnost/${view}/${site.commit}/${link.path}`
      && fs.existsSync(path.resolve(here, "..", link.path));
  }), "mods: guides, sources and schema refer to this build");
  await page.context().grantPermissions(["clipboard-read", "clipboard-write"], { origin });
  await page.locator("#agents [data-copy-target]").first().click();
  const prompt = await page.evaluate(() => navigator.clipboard.readText());
  check(prompt.includes("docs/game/mods-for-agents.md") && prompt.includes("[6, 6]"), "mods: copy the agent task");
  await page.goto(`${rootUrl}mods/`);
  for (const width of [1440, 932, 768, 390, 320]) {
    await page.setViewportSize({ width, height: 900 });
    const fits = await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth
      && [...document.querySelectorAll("main [download], main pre, .site-header .btn")]
        .every((el) => el.getBoundingClientRect().right <= window.innerWidth && el.scrollWidth <= el.clientWidth + 1));
    check(fits, `mods: buttons and code fit at ${width}px`);
    if (width === 1440 || width === 390) {
      await page.screenshot({ path: path.join(outDir, `site-mods-${width}.png`), fullPage: true });
    }
  }
  await page.locator("[data-nav-toggle]").click();
  check(await page.locator("#mobile-drawer [aria-current]").isVisible(), "mods: current page in mobile navigation");
  await page.setViewportSize({ width: 844, height: 390 });
  const mobilePlay = page.locator("#mobile-drawer a[href='../play/']");
  await mobilePlay.scrollIntoViewIfNeeded();
  check(await mobilePlay.evaluate((a) => a.getBoundingClientRect().bottom <= innerHeight),
    "mods: the last navigation link is reachable on a short screen");
  await page.keyboard.press("Escape");
  const noJs = await browser.newPage({ javaScriptEnabled: false, viewport: { width: 390, height: 844 } });
  await noJs.goto(`${rootUrl}mods/`);
  check(await noJs.locator("#make").isVisible() && await noJs.locator("#agents pre").first().isVisible()
    && !(await noJs.locator("#agents button").first().isVisible()), "mods: instructions usable without JavaScript");
  for (const name of [
    "Field-Command.zip", "Frost-and-Ember.zip", "Second-Wind.zip", "Second-Wind-Ability.zip", "Signal-Reach.zip",
    "Opening-Funds.zip", "Lookout.zip", "Crosscurrent.zip", "Breakwater.zip",
  ]) {
    const [download] = await Promise.all([
      noJs.waitForEvent("download"),
      noJs.locator(`[download][href="${name}"]`).click(),
    ]);
    const received = fs.readFileSync(await download.path());
    check(download.suggestedFilename() === name && received.equals(fs.readFileSync(path.resolve(here, "../site/mods", name))),
      `mods: download ${name} unchanged without JavaScript`);
  }
  await noJs.close();
  await page.setViewportSize(size);

  // 5. Custom 404 recovery checks at BOTH root-hosted and project-subpath deployments (P1.6)
  const root404Origin = `http://127.0.0.1:${root404Server.address().port}`;
  const sub404Origin = `http://127.0.0.1:${subpath404Server.address().port}`;
  await page.goto(`${root404Origin}/missing/article`, { waitUntil: "networkidle" });
  await page.waitForTimeout(150);
  const root404Href = await page.locator("#nav-links a.primary").getAttribute("href");
  check(root404Href === "/play/", `404.html: root-hosted missing path recovers to /play/ (${root404Href})`);

  await page.goto(`${sub404Origin}${base}missing/article`, { waitUntil: "networkidle" });
  await page.waitForTimeout(150);
  const sub404Href = await page.locator("#nav-links a.primary").getAttribute("href");
  check(sub404Href === `${base}play/`, `404.html: subpath-hosted missing path recovers to ${base}play/ (${sub404Href})`);

  // Mobile 390x844 landing hero imagery visible inside first fold
  await page.setViewportSize({ width: 390, height: 844 });
  await page.goto(rootUrl, { waitUntil: "networkidle" });
  const mobileHeroImgTop = await page.locator("[data-spotlight-img]").evaluate((el) => el.getBoundingClientRect().top);
  const mobileHeroOverflow = await page.evaluate(() => document.documentElement.scrollWidth > window.innerWidth);
  check(mobileHeroImgTop < 700 && !mobileHeroOverflow, `landing mobile: artwork visible in first 390x844 viewport (img top=${Math.round(mobileHeroImgTop)}px)`);
  await page.setViewportSize(size);

  check(failed404.length === 0, `static pages have no 404s (${failed404.join(", ")})`);

  // 6. Play page (browser game client) checks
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
  const ready = async () => {
    await page.waitForFunction(
      () => document.getElementById("loader").hidden || !document.getElementById("retry").hidden,
      null,
      { timeout: 180_000 },
    );
    if (!(await page.locator("#loader").isHidden())) throw new Error(await page.locator("#message").innerText());
    await steady();
  };

  await page.goto(playUrl);
  await ready();
  const pack = await mounted();
  check(/^mounted:\d+$/.test(pack), `the pack loads by itself (${pack})`);
  check(
    site.pack.some((a) => a.name === "glasnost-hd.mix"),
    "site.json bundles glasnost-hd.mix for HiDPI rendering",
  );
  check(packRequests() === site.pack.length, `each archive is downloaded once (${packRequests()} of ${site.pack.length})`);
  const visible = `${await page.title()} ${await page.locator("body").innerText()}`;
  check(!/electronic arts|command & conquer|red alert|yuri/i.test(visible), "the play page names no other game");
  check(page.url() === playUrl, "the address stays as it was");
  check((await page.locator("#source").getAttribute("href")).endsWith(`/tree/${site.commit}`), "the play source link names the commit");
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
  const scale = 1.75;
  await page.mouse.click(large.width / 2 + 245 * scale, large.height / 2 + 200 * scale);
  const started = await page
    .waitForFunction(() => (document.body.dataset.glasnostView ?? "") !== "", null, { timeout: 240_000 })
    .then(() => true, () => false);
  await shot("game");
  check(started, "a skirmish starts");
  check(await page.locator("#about").isHidden(), "the links leave with the first key in the game");

  // Rules for an installed game can bypass the hosted pack completely.
  await page.setViewportSize(size);
  const localRules = async (file) => {
    await page.goto(`${playUrl}&rules=pick`);
    await page.locator("#rules-input").setInputFiles(path.resolve(here, "../data/synthetic/user-rules", file));
  };
  await localRules("setup.jsonc");
  await page.locator("#rules-folder").check();
  await shot("rules");
  await page.getByRole("button", { name: "Use rules", exact: true }).click();
  await ready();
  check(!(await mounted()) && packRequests() === before, "rules for a local installation skip the hosted pack");
  await page.locator("#glasnost-folder").setInputFiles(folder);
  await page.waitForFunction(() => document.body.dataset.glasnostMount, null, { timeout: 60_000 });
  check((await mounted()) === own, "local rules load with the selected game folder");

  await localRules("duel.jsonc");
  await page.getByRole("button", { name: "Use rules", exact: true }).click();
  await ready();
  check((await mounted()) === pack, "replacement rules also load with the built-in pack");
  await page.keyboard.press("Enter");
  await page.keyboard.press("Enter");
  await steady();
  // The laptop viewport uses 150% scale. Click Start on the drawn setup.
  await page.mouse.click(size.width / 2 + 245 * 1.5, size.height / 2 + 200 * 1.5);
  const duel = await page
    .waitForFunction(() => !!document.body.dataset.glasnostView, null, { timeout: 120_000 })
    .then(() => true, () => false);
  await shot("duel");
  check(duel, "the replacement skirmish starts");

  // HiDPI 2× check on the hosted site: verifies glasnost-hd.mix activates
  // native 2× battlefield rendering in the browser.
  const hidpiCtx = await browser.newContext({ viewport: size, deviceScaleFactor: 2 });
  try {
    const hdPage = await hidpiCtx.newPage();
    hdPage.on("pageerror", (e) => check(false, `hidpi page error: ${e.message}`));
    await hdPage.goto(playUrl);
    await hdPage.waitForFunction(
      () => document.getElementById("loader").hidden || !document.getElementById("retry").hidden,
      null,
      { timeout: 180_000 },
    );
    if (!(await hdPage.locator("#loader").isHidden())) {
      throw new Error(await hdPage.locator("#message").innerText());
    }
    // A key is lost on a screen that is not drawn yet, and a 2x frame in
    // software can take longer than any fixed wait, or than steady() allows.
    const drawn = () => hdPage.evaluate(
      () => new Promise((r) => requestAnimationFrame(() => requestAnimationFrame(r))),
    );
    await drawn();
    await hdPage.locator("canvas").focus();
    await hdPage.keyboard.press("Enter");
    await hdPage.keyboard.press("Enter");
    await hdPage.waitForFunction(() => document.body.dataset.glasnostMap === "setup", null, { timeout: 120_000 });
    await drawn();
    await hdPage.keyboard.press("Shift+Tab");
    await hdPage.keyboard.press("Space");
    const hdStarted = await hdPage
      .waitForFunction(() => (document.body.dataset.glasnostView ?? "") !== "", null, { timeout: 120_000 })
      .then(() => true, () => false);
    await hdPage.waitForTimeout(500);
    const hdScale = await hdPage.evaluate(() => document.body.dataset.glasnostRenderScale ?? "");
    const hdDisplay = await hdPage.evaluate(() => document.body.dataset.glasnostDisplay ?? "");
    await hdPage.screenshot({ path: path.join(outDir, "site-game-2x.png") });
    check(
      hdStarted && hdScale === "2",
      `hosted HiDPI skirmish renders at 2x (render_scale=${hdScale}, display=${hdDisplay})`,
    );
  } finally {
    await hidpiCtx.close();
  }

  const plain = await launch(["--disable-gpu", "--disable-3d-apis"]);
  try {
    const page = await plain.newPage();
    await page.goto(playUrl);
    await page.locator("#retry").waitFor({ timeout: 60_000 });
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
  subpath404Server.close();
  root404Server.close();
  fs.rmSync(folder, { recursive: true, force: true });
}
process.exit(failures.length === 0 ? 0 : 1);
