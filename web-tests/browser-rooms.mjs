// Run after cargo xtask site. Isolated browser contexts play through a static
// project subpath. No relay or external signaling service is needed.
// --codes-only skips the first match. --three-players adds a mixed-invite
// game and checks that two peers can continue after the third drops.
import assert from "node:assert/strict";
import fs from "node:fs";
import http from "node:http";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { localCodes } from "./signal-fixture.mjs";

const dist = fileURLToPath(new URL("../dist/site/", import.meta.url));
const out = fileURLToPath(new URL("./out/", import.meta.url));
fs.mkdirSync(out, { recursive: true });
const types = { ".html": "text/html", ".js": "text/javascript", ".wasm": "application/wasm", ".json": "application/json" };
const server = http.createServer((request, response) => {
  const url = new URL(request.url, "http://localhost");
  const file = path.join(dist, url.pathname.slice("/project/".length) + (url.pathname.endsWith("/") ? "index.html" : ""));
  if (!url.pathname.startsWith("/project/") || !file.startsWith(dist) || !fs.existsSync(file)) {
    response.writeHead(404).end();
    return;
  }
  response.writeHead(200, { "Content-Type": types[path.extname(file)] ?? "application/octet-stream" });
  fs.createReadStream(file).pipe(response);
});
await new Promise(resolve => server.listen(0, "127.0.0.1", resolve));
const play = `http://127.0.0.1:${server.address().port}/project/play/`;
const browser = await chromium.launch({
  // As in rtc.mjs, a headless runner may have no mDNS resolver.
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist",
    "--disable-features=WebRtcHideLocalIpsWithMdns"],
});
const errors = [];
const sockets = [];
async function player() {
  const page = await browser.newPage({ viewport: { width: 1040, height: 760 } });
  page.on("pageerror", error => { console.error(error.message); errors.push(error.message); });
  page.on("websocket", ws => sockets.push(ws.url()));
  page.setDefaultTimeout(45000);
  return page;
}
let host = await player();
const guest = await player();
const frames = page => page.evaluate(() => new Promise(resolve =>
  requestAnimationFrame(() => requestAnimationFrame(() => requestAnimationFrame(() => resolve())))));
async function shot(page, name) {
  await frames(page);
  await page.screenshot({ path: path.join(out, "browser-" + name + ".png") });
}
async function load(page, address = play) {
  const url = new URL(address);
  url.searchParams.set("probe", "1");
  url.searchParams.set("backend", "webgl2");
  await page.goto(url.href);
  await page.waitForFunction(() => document.getElementById("loader").hidden || !document.getElementById("retry").hidden, null, { timeout: 180000 });
  assert(await page.locator("#loader").isHidden(), await page.locator("#message").innerText());
  await frames(page);
  await page.locator("canvas").focus();
}
async function waitState(page, state) {
  await page.waitForFunction(value => document.body.dataset.glasnostRoom === value, state);
  await frames(page);
}
async function multiplayer(page) {
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await waitState(page, "multiplayer");
}
const button = (page, name) => page.getByRole("button", { name, exact: true }).click();
async function output(page) {
  await page.locator("#br-out").waitFor({ state: "visible" });
  return page.locator("#br-out").inputValue();
}
async function agreed(players) {
  const games = await Promise.all(players.map(async page => {
    await page.waitForFunction(() => {
      const state = document.body.dataset.glasnostRoom || "";
      return state.startsWith("game ") && Number(state.split(" ")[1]) >= 2;
    }, null, { timeout: 180000 });
    return page.evaluate(() => document.body.dataset.glasnostStart);
  }));
  assert.match(games[0], /^[0-9a-f]{64}$/);
  for (const start of games) assert.equal(start, games[0]);
  console.log(games.length + " peers agreed on two checkpoints");
}
async function manual() {
  await load(host);
  await multiplayer(host);
  await shot(host, "menu");
  await host.mouse.click(375, 295);
  await host.setViewportSize({ width: 320, height: 600 });
  await shot(host, "phone");
  assert(await host.locator("#browser-invite").evaluate(el => el.scrollWidth <= el.clientWidth));
  await host.setViewportSize({ width: 1040, height: 760 });
  await button(host, "Create invite");
  const url = await output(host);
  console.log("Invite ready", url.length);
  assert(url.startsWith(play + "#invite=GL1."));
  await button(host, "Back to room");
  await waitState(host, "lobby 1 0 0");
  await host.mouse.click(540, 630);
  assert.equal(await output(host), url, "the current invite survives a visit to the room");
  await load(guest, url);
  await waitState(guest, "multiplayer");
  await shot(guest, "invited");
  await guest.mouse.click(660, 295);
  await guest.locator("#br-in").waitFor();
  assert.equal(new URL(guest.url()).hash, "");
  await button(guest, "Create reply");
  const reply = await output(guest);
  console.log("Reply ready", reply.length);
  await host.locator("#br-in").fill(url);
  await button(host, "Connect");
  assert.match(await host.locator("#br-status").innerText(), /complete Glasnost reply/);
  await host.locator("#br-in").fill(reply);
  await button(host, "Connect");
  await Promise.all([host, guest].map(page => page.locator("#browser-invite").waitFor({ state: "hidden" })));
  console.log("Channels open");
  await Promise.all([host, guest].map(page => waitState(page, "lobby 2 0 0")));
  await guest.mouse.click(600, 736);
  await guest.keyboard.type("hello");
  await guest.keyboard.press("Enter");
  await waitState(host, "lobby 2 0 1");
  await guest.mouse.click(825, 630);
  await waitState(host, "lobby 2 1 1");
  await shot(host, "lobby");
  console.log("Guest joined, chatted and marked ready");
  await host.mouse.click(825, 630);
  await agreed([host, guest]);
  await shot(guest, "game");
  await host.close();
  await waitState(guest, "multiplayer");
  await shot(guest, "ended");
  console.log("Host exit returned the guest to multiplayer");
  assert.deepEqual(errors, []);
  assert.deepEqual(sockets, []);
}

async function shortCodes() {
  const service = localCodes();
  const endpoint = "wss://rooms.invalid/";
  for (const page of [host, guest]) {
    await page.routeWebSocket(endpoint + "**", service.route);
    await load(page, play + "?signal=" + encodeURIComponent(endpoint));
    await multiplayer(page);
  }
  await host.mouse.click(375, 295);
  await button(host, "Create room code");
  await host.locator("#br-code").waitFor();
  const code = await host.locator("#br-code").innerText();
  assert.match(code, /^[0-9A-HJKMNP-TV-Z]{8}$/);
  await guest.mouse.click(660, 295);
  await guest.locator("#br-in").fill("bad");
  await button(guest, "Join");
  assert.match(await guest.locator("#br-status").innerText(), /complete Glasnost invite/);
  await guest.keyboard.press("Escape");
  await waitState(guest, "multiplayer");
  await guest.mouse.click(660, 295);
  await guest.locator("#br-in").fill(code.toLowerCase());
  await button(guest, "Join");
  await Promise.all([host, guest].map(page => waitState(page, "lobby 2 0 0")));
  assert.deepEqual(service.messages, ["host", "guest"]);
  assert(service.closed(), "signaling ends once the reply has been forwarded");
  await guest.mouse.click(825, 630);
  await waitState(host, "lobby 2 1 0");
  if (process.argv.includes("--three-players")) {
    // Change a closed row to Open. The existing guest becomes unready.
    await host.mouse.click(222, 237);
    await waitState(host, "lobby 2 0 0");
    await host.mouse.click(540, 630);
    await button(host, "Create invite");
    const newcomer = await player();
    await load(newcomer, await output(host));
    await waitState(newcomer, "multiplayer");
    await newcomer.mouse.click(660, 295);
    await button(newcomer, "Create reply");
    await host.locator("#br-in").fill(await output(newcomer));
    await button(host, "Connect");
    const players = [host, guest, newcomer];
    await Promise.all(players.map(page => waitState(page, "lobby 3 0 0")));
    for (const page of [guest, newcomer]) await page.mouse.click(825, 630);
    await waitState(host, "lobby 3 2 0");
    await shot(host, "three");
    await host.mouse.click(825, 630);
    await agreed(players);
    await newcomer.close();
    for (const page of [host, guest]) {
      await page.waitForFunction(() => {
        const state = document.body.dataset.glasnostRoom ?? "";
        return state.startsWith("game ") && Number(state.split(" ")[1]) >= 6;
      }, null, { timeout: 90000 });
    }
    console.log("The remaining peers agreed after the new guest dropped");
    return;
  }
  await guest.mouse.click(680, 630);
  await waitState(host, "lobby 1 0 0");
  assert.deepEqual(service.messages, ["host", "guest"]);
  console.log("Short-code peers can ready and leave after signaling stops");
}

try {
  if (!process.argv.includes("--codes-only")) {
    await manual();
    host = await player();
  }
  await shortCodes();
  assert.deepEqual(errors, []);
} catch (error) {
  for (const [page, name] of [[host, "host"], [guest, "guest"]]) {
    if (!page.isClosed()) {
      await page.screenshot({
        path: path.join(out, "browser-error-" + name + ".png"),
        mask: [page.locator("#br-in, #br-out, #br-code")],
      }).catch(() => {});
      console.log(name, await page.locator("#br-status").allInnerTexts(), await page.evaluate(() => document.body.dataset.glasnostRoom));
    }
  }
  throw error;
} finally {
  await browser.close();
  server.close();
}
