// Mobile responsive UI and touch interaction check in a browser
// (serves dist/web with `?mode=game&probe=1`; no install required for core
// checks, optional `--install DIR` also exercises Multiplayer keyboard bridge,
// Skirmish Setup scrolling, and In-Game compact HUD).
//
// Checks both a portrait phone (393x852 @ 3x DPR) and a landscape phone
// (852x393 @ 3x DPR) with real deviceScaleFactor and CDP touch events:
//   - Display factor stays 3 under Auto (never drops to 1x on portrait/landscape phones);
//   - Canvas fills the full mobile viewport and `#glasnost-text` has font-size >= 16px;
//   - Tapping Settings via touch opens the responsive scrollable Settings screen;
//   - Touch-dragging scrolls Settings and tapping the sticky Back button returns to Menu.
//
// Usage: node mobile.mjs [--dist ../dist/web] [--out out] [--install DIR] [--executable PATH] [--headed]
// Exit code 0 when every check passes. Writes <out>/mobile-*.png.

import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import * as playwright from "playwright";

const here = path.dirname(fileURLToPath(import.meta.url));
const args = Object.fromEntries(
  process.argv.slice(2).reduce((acc, a, i, all) => {
    if (a.startsWith("--")) acc.push([a.slice(2), all[i + 1]?.startsWith("--") ? true : all[i + 1] ?? true]);
    return acc;
  }, []),
);
const dist = path.resolve(here, args.dist ?? "../dist/web");
const outDir = path.resolve(here, args.out ?? "out");

const types = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm" };
const server = http.createServer((req, res) => {
  const rel = decodeURIComponent(new URL(req.url, "http://x").pathname).replace(/^\/+/, "") || "index.html";
  const file = path.join(dist, rel);
  if (!file.startsWith(dist) || !fs.existsSync(file)) {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { "Content-Type": types[path.extname(file)] ?? "application/octet-stream" });
  fs.createReadStream(file).pipe(res);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const url = `http://127.0.0.1:${server.address().port}/?backend=webgl2&mode=game&probe=1`;

const failures = [];
const check = (ok, what) => {
  console.log(`${ok ? "ok  " : "FAIL"} ${what}`);
  if (!ok) failures.push(what);
};

async function runCase(label, size, ratio) {
  const executablePath =
    typeof args.executable === "string"
      ? args.executable
      : process.env.PLAYWRIGHT_CHROMIUM_EXECUTABLE_PATH;
  const browser = await playwright.chromium.launch({
    headless: !args.headed,
    ...(executablePath ? { executablePath } : {}),
    args: [
      "--use-angle=swiftshader",
      "--enable-unsafe-swiftshader",
      "--ignore-gpu-blocklist",
      `--force-device-scale-factor=${ratio}`,
      `--window-size=${size.width},${size.height}`,
    ],
  });
  try {
    const context = await browser.newContext({
      viewport: null,
      hasTouch: true,
    });
    const page = await context.newPage();
    page.on("console", (m) => {
      if (/error|panic/i.test(m.text())) console.log(`[${label} console] ${m.text().split("\n")[0]}`);
    });
    page.on("pageerror", (e) => {
      console.log(`[${label} pageerror] ${e.message}`);
      failures.push(`${label} pageerror: ${e.message}`);
    });

    const cdp = await context.newCDPSession(page);
    const touches = (type, points) => cdp.send("Input.dispatchTouchEvent", { type, touchPoints: points });
    const tap = async (x, y) => {
      await touches("touchStart", [{ x, y, id: 1 }]);
      await page.waitForTimeout(40);
      await touches("touchEnd", []);
      await page.waitForTimeout(400);
    };
    const data = () => page.evaluate(() => ({ ...document.body.dataset }));
    const display = async () => {
      const [physical, factor, v, scale] = ((await data()).glasnostDisplay ?? "").split(" ");
      const pair = (s) => (s ?? "0x0").split("x").map(Number);
      return { physical: pair(physical), factor: Number(factor), view: pair(v), scale: Number(scale) };
    };

    await page.goto(url);
    await page.waitForFunction(() => ["presented", "error"].includes(document.body.dataset.glasnostStatus), null, {
      timeout: 120_000,
    });
    const status = await data();
    if (status.glasnostStatus === "error") throw new Error(`${label} error: ${status.glasnostDetail}`);
    await page.waitForTimeout(500);

    const metrics = await page.evaluate(() => {
      const c = document.querySelector("canvas");
      const inp = document.getElementById("glasnost-text");
      const safe = document.getElementById("glasnost-safe");
      const fontSize = inp ? parseFloat(getComputedStyle(inp).fontSize) : 0;
      return {
        cssW: c.clientWidth,
        cssH: c.clientHeight,
        w: c.width,
        h: c.height,
        dpr: devicePixelRatio,
        hasBridge: Boolean(inp),
        hasSafeProbe: Boolean(safe),
        bridgeFontSize: fontSize,
      };
    });
    const d = await display();
    console.log(`[${label}] canvas=${metrics.w}x${metrics.h} css=${metrics.cssW}x${metrics.cssH} dpr=${metrics.dpr} display=${JSON.stringify(d)}`);

    check(d.factor === ratio, `${label}: Auto display factor stays ${ratio} (got ${d.factor})`);
    check(d.view[0] >= 320 && d.view[1] >= 280, `${label}: logical view ${d.view.join("x")} is readable`);
    check(metrics.hasBridge && metrics.bridgeFontSize >= 16, `${label}: #glasnost-text bridge ready (font-size ${metrics.bridgeFontSize}px)`);
    check(metrics.hasSafeProbe, `${label}: #glasnost-safe probe element present`);

    fs.mkdirSync(outDir, { recursive: true });
    // Verify safe-area inset propagation from #glasnost-safe -> Rust Client -> data-glasnost-insets.
    await page.evaluate(() => {
      const safe = document.getElementById("glasnost-safe");
      safe.style.paddingTop = "44px";
      safe.style.paddingBottom = "28px";
      window.dispatchEvent(new Event("resize"));
    });
    await page.waitForTimeout(300);
    const insetsApplied = (await data()).glasnostInsets ?? "";
    check(
      insetsApplied.startsWith("44,0,28,0"),
      `${label}: #glasnost-safe insets propagate to Rust layout (got "${insetsApplied}")`,
    );
    await page.screenshot({ path: path.join(outDir, `mobile-${label}-menu-safe.png`) });
    await page.evaluate(() => {
      const safe = document.getElementById("glasnost-safe");
      safe.style.paddingTop = "";
      safe.style.paddingBottom = "";
      window.dispatchEvent(new Event("resize"));
    });
    await page.waitForTimeout(300);

    const menuPng = await page.screenshot({ path: path.join(outDir, `mobile-${label}-menu.png`) });

    // Open Settings via touch tap on both portrait and landscape.
    const settingsPos =
      label === "portrait"
        ? { x: Math.round(metrics.cssW / 2), y: 558 }
        : { x: Math.round(metrics.cssW * 0.65), y: Math.round(metrics.cssH * 0.62) };
    await tap(settingsPos.x, settingsPos.y);
    const settingsTopPng = await page.screenshot({ path: path.join(outDir, `mobile-${label}-settings.png`) });
    check(!menuPng.equals(settingsTopPng), `${label}: tapping Settings opens compact Settings screen`);

    // In portrait, Settings fits cleanly on one screen with desktop keybindings
    // collapsed under "Keyboard controls (Show)" — tap it to reveal bindings,
    // then touch-drag scroll through them.
    const sx = Math.round(metrics.cssW / 2);
    if (label === "portrait") {
      await tap(sx, 594);
      const settingsExpandedPng = await page.screenshot({
        path: path.join(outDir, `mobile-${label}-settings-keys.png`),
      });
      check(
        !settingsTopPng.equals(settingsExpandedPng),
        `${label}: tapping Keyboard controls expands desktop keybindings`,
      );
    }

    // Touch-drag upwards inside Settings viewport to scroll down.
    const beforeScrollPng = await page.screenshot();
    await touches("touchStart", [{ x: sx, y: Math.round(metrics.cssH * 0.72), id: 2 }]);
    for (let k = 1; k <= 6; k++) {
      await touches("touchMove", [{ x: sx, y: Math.round(metrics.cssH * (0.72 - 0.08 * k)), id: 2 }]);
      await page.waitForTimeout(25);
    }
    await touches("touchEnd", []);
    await page.waitForTimeout(500);
    const settingsScrolledPng = await page.screenshot({
      path: path.join(outDir, `mobile-${label}-settings-scrolled.png`),
    });
    check(!beforeScrollPng.equals(settingsScrolledPng), `${label}: touch-dragging scrolls compact Settings`);

    // Tap sticky Back button at bottom-right of Settings footer to return to Menu.
    await tap(Math.round(metrics.cssW * 0.75), metrics.cssH - 26);
    const returnedPng = await page.screenshot();
    check(!returnedPng.equals(settingsScrolledPng), `${label}: sticky Back returns from Settings to Menu`);

    // Verify the `#glasnost-text` IME bridge delivers live composing text into
    // Rust WASM's event loop BEFORE `compositionend` (confirmed via
    // `data-glasnost-ime`, written by `GameApp::user_event` in probe mode) and
    // never resets `input.value` mid-composition.
    const imeObserved = [];
    await page.evaluate(() => {
      const inp = document.getElementById("glasnost-text");
      inp.value = "";
      inp.dispatchEvent(new CompositionEvent("compositionstart", { data: "" }));
    });
    for (const word of ["t", "teh", "the"]) {
      await page.evaluate((w) => {
        const inp = document.getElementById("glasnost-text");
        inp.value = w;
        inp.dispatchEvent(new InputEvent("input", { data: w, isComposing: true, inputType: "insertCompositionText" }));
      }, word);
      await page.waitForTimeout(120);
      const state = await page.evaluate(() => ({
        dom: document.getElementById("glasnost-text").value,
        wasm: document.body.dataset.glasnostIme ?? "",
      }));
      imeObserved.push(state);
    }
    await page.evaluate(() => {
      const inp = document.getElementById("glasnost-text");
      inp.dispatchEvent(new CompositionEvent("compositionend", { data: "the" }));
    });
    await page.waitForTimeout(120);
    const imeAfterEnd = await page.evaluate(() => {
      const inp = document.getElementById("glasnost-text");
      const res = { dom: inp.value, wasm: document.body.dataset.glasnostIme ?? "" };
      inp.value = "";
      return res;
    });
    const imeOk =
      imeObserved.length === 3 &&
      imeObserved[0].dom === "t" &&
      imeObserved[0].wasm === "t" &&
      imeObserved[1].dom === "teh" &&
      imeObserved[1].wasm === "teh" &&
      imeObserved[2].dom === "the" &&
      imeObserved[2].wasm === "the" &&
      imeAfterEnd.dom === "the" &&
      imeAfterEnd.wasm === "the";
    check(
      imeOk,
      `${label}: #glasnost-text delivers live Android IME composition & autocorrect to Rust WASM (${JSON.stringify({ imeObserved, imeAfterEnd })})`,
    );

    // Optional full install checks (Multiplayer virtual keyboard bridge + live composition + Skirmish Setup).
    if (typeof args.install === "string" && label === "portrait") {
      await page.locator("#glasnost-folder").setInputFiles(path.resolve(args.install));
      await page.waitForTimeout(Number(args.load ?? 20_000));
      // Tap Multiplayer (2nd button in portrait column).
      await tap(sx, 450);
      await page.screenshot({ path: path.join(outDir, `mobile-${label}-multiplayer.png`) });
      // Tap "Room code" field to trigger `#glasnost-text` mobile keyboard bridge.
      const hasWebRTC = await page.evaluate(() => typeof RTCPeerConnection === "function");
      await tap(sx, hasWebRTC ? 290 : 210);
      const focused = await page.evaluate(() => document.activeElement?.id === "glasnost-text");
      check(focused, `${label}: tapping canvas text field via touch focuses #glasnost-text`);
      // Compose live characters WITHOUT firing compositionend yet — canvas text must mirror live!
      await page.evaluate(() => {
        const inp = document.getElementById("glasnost-text");
        inp.dispatchEvent(new CompositionEvent("compositionstart", { data: "" }));
        for (const v of ["A", "AB", "ABX", "ABCD"]) {
          inp.value = v;
          inp.dispatchEvent(new InputEvent("input", { data: v, isComposing: true, inputType: "insertCompositionText" }));
        }
      });
      await page.waitForTimeout(250);
      const midText = (await data()).glasnostText ?? "";
      check(
        midText === "ABCD",
        `${label}: live composing text mirrors into canvas before compositionend (got "${midText}")`,
      );
      await page.evaluate(() => {
        const inp = document.getElementById("glasnost-text");
        inp.dispatchEvent(new CompositionEvent("compositionend", { data: "ABCD" }));
      });
      await page.waitForTimeout(200);
      const endText = (await data()).glasnostText ?? "";
      check(endText === "ABCD", `${label}: composed text stays intact on compositionend (got "${endText}")`);
      // Tap keyboard toolbar Done button to dismiss typing & blur `#glasnost-text`.
      await tap(metrics.cssW - 44, metrics.cssH - 22);
      const blurred = await page.evaluate(() => document.activeElement?.id !== "glasnost-text");
      check(blurred, `${label}: tapping Done blurs #glasnost-text`);
    }
  } finally {
    await browser.close();
  }
}

try {
  await runCase("portrait", { width: 393, height: 852 }, 3);
  await runCase("landscape", { width: 852, height: 393 }, 3);
} catch (e) {
  failures.push(e.message);
  console.error(`FAIL: ${e.message}`);
} finally {
  server.close();
}
console.log(failures.length === 0 ? "mobile: all checks passed" : `mobile: ${failures.length} failed`);
process.exit(failures.length === 0 ? 0 : 1);
