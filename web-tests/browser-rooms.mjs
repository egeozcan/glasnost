// Run after cargo xtask site. Isolated browser contexts play through a static
// project subpath. No relay or external signaling service is needed.
// --codes-only skips the first match. --three-players adds a mixed-invite
// game and checks that two peers can continue after the third drops.
// --mods exercises a shared Second Wind ZIP over WebRTC with a fresh guest.
// --resume saves that game, closes both browsers and starts a fresh room.
// --ordered NATIVE_LOG replaces and reorders patches in the host manager.
// --relay-guest PORT CODE is launched by the native mixed_room test.
// --live uses the built site's real signaling URL with local Pages assets.
import assert from "node:assert/strict";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { chromium } from "playwright";
import { localCodes } from "./signal-fixture.mjs";
import { matchOptions, needle, resident } from "./mod-fixture.mjs";

const dist = fileURLToPath(new URL("../dist/site/", import.meta.url));
const out = fileURLToPath(new URL("./out/", import.meta.url));
const live = process.argv.includes("--live");
const mixed = process.argv.includes("--relay-guest");
const resume = process.argv.includes("--resume");
const ordered = process.argv.includes("--ordered");
const options = resume && !ordered;
const native = ordered ? fs.readFileSync(process.argv[process.argv.indexOf("--ordered") + 1], "utf8") : null;
assert(!mixed || !live);
const { signal } = JSON.parse(fs.readFileSync(path.join(dist, "site.json"), "utf8"));
if (live) assert(signal, "Configure dist/site with node xtask/site-signal.mjs before using --live");
const endpoint = signal ?? "wss://rooms.invalid/";
const root = mixed ? "http://127.0.0.1/project/" : live ? "https://egeozcan.github.io/glasnost/" : "https://example.invalid/project/";
const play = root + "play/";
fs.mkdirSync(out, { recursive: true });
const browser = await chromium.launch({
  // As in rtc.mjs, a headless runner may have no mDNS resolver.
  args: ["--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--ignore-gpu-blocklist",
    "--disable-features=WebRtcHideLocalIpsWithMdns"],
});
const errors = [];
const sockets = [];
let service;
async function player() {
  const page = await browser.newPage({ viewport: { width: 1040, height: 760 } });
  page.on("pageerror", error => { console.error(error.message); errors.push(error.message); });
  page.on("websocket", ws => {
    sockets.push(ws);
    ws.on("socketerror", error => console.error("Signaling error:", error.replace(/v1\/[^/]+/g, "v1/[code]")));
  });
  if (!live && !mixed) await page.routeWebSocket("**", ws => {
    if (service) return service.route(ws);
    errors.push("An unexpected WebSocket opened during a manual invite");
    return ws.close();
  });
  // Serve the unmerged build in a fresh context at its intended origin.
  // Only an explicit --live run can send a WebSocket to the Worker.
  await page.route("**/*", route => {
    const url = new URL(route.request().url());
    if (!url.href.startsWith(root)) return route.abort();
    const relative = url.pathname.slice(new URL(root).pathname.length);
    const file = path.join(dist, relative, relative.endsWith("/") ? "index.html" : "");
    if (!file.startsWith(dist) || !fs.existsSync(file)) return route.fulfill({ status: 404 });
    return route.fulfill({ path: file });
  });
  page.setDefaultTimeout(45000);
  return page;
}
let host = await player();
let guest = await player();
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
  console.log(games.length === 1
    ? "Browser agreed with the native host on two checkpoints"
    : games.length + " peers agreed on two checkpoints");
}
async function selectMods(page, files, reorder = false) {
  // Keep Chromium's picker interception active from before the first
  // gesture through Replace ZIP. A per-click waiter alone can race the
  // browser enabling interception, especially on a busy runner.
  let choosers = 0;
  const countChooser = () => choosers++;
  page.on("filechooser", countChooser);
  async function list(state) {
    await page.waitForFunction(value => document.body.dataset.glasnostMods === value, state);
    await frames(page);
  }
  async function pick(x, y, file) {
    const [dialog] = await Promise.all([page.waitForEvent("filechooser"), page.mouse.click(x, y)]);
    assert.equal(await dialog.element().getAttribute("id"), "glasnost-mod");
    await dialog.setFiles(typeof file === "string" ? path.join(dist, "mods", file) : file);
  }
  await page.waitForFunction(() => document.body.dataset.glasnostMod === "base");
  // Step back past Saves & replays to Mods.
  await page.keyboard.press("ArrowUp");
  await page.keyboard.press("ArrowUp");
  await frames(page);
  await page.keyboard.press("Enter");
  await list("draft/0/0/0");
  for (const [i, file] of files.entries()) {
    await pick(215, 80, file);
    await list("draft/0/" + (i+1) + "/" + (i+1));
  }
  if (reorder) {
    // Replace the third ZIP before sharing. Only the new bytes in the
    // correct slot can give both peers the expected hash after the move.
    await pick(850, 390, needle(57));
    await frames(page);
    await list("draft/0/4/4");
    // Move Needle 57 below Needle 61. The result is checked in both games.
    // Step back past Apply, Cancel, Catalog, Save profile, Comic Boom's Enable
    // button, Remove and Replace ZIP to the last loaded ZIP's Up action.
    for (let i = 0; i < 8; i++) await page.keyboard.press("ArrowUp");
    await frames(page);
    await page.keyboard.press("Enter");
    await shot(page, "mods-ordered");
    await page.setViewportSize({ width: 320, height: 600 });
    await shot(page, "manager-phone");
    await page.keyboard.press("PageDown");
    await shot(page, "manager-phone-down");
    await page.setViewportSize({ width: 1040, height: 760 });
    await frames(page);
  }
  await page.mouse.click(820, 710);
  await list("closed/" + files.length);
  await page.waitForFunction(() => document.body.dataset.glasnostMod === "active");
  page.off("filechooser", countChooser);
  assert.equal(choosers, files.length + Number(reorder), "one picker per Add or Replace ZIP");
}

// Serve the whole room, including the game, through manual invites
// without any signaling or file server. Only the host has the ZIPs.
async function sharedMod() {
  await load(host);
  await selectMods(host, ordered
    ? ["Frost-and-Ember.zip", "Second-Wind-Ability.zip", needle(59), needle(61)]
    : options ? ["Second-Wind.zip", matchOptions()] : ["Second-Wind.zip"], ordered);
  await multiplayer(host);
  await host.mouse.click(375, 295);
  await waitState(host, "sharing");
  await shot(host, "mod-host");
  assert(await host.locator("#browser-invite").isHidden());
  if (options) {
    await host.keyboard.press("ArrowDown");
    await host.keyboard.press("Enter");
    await waitState(host, "mod-options");
    // Toggle waves and step the ticket count once before the room exists.
    for (const key of ["ArrowDown", "Enter", "ArrowDown", "ArrowDown", "ArrowRight", "Escape"])
      await host.keyboard.press(key);
    await waitState(host, "sharing");
    await host.keyboard.press("ArrowDown");
  }
  await host.keyboard.press("ArrowDown");
  await host.keyboard.press("Enter");
  await host.locator("#browser-invite").waitFor();
  await load(guest);
  await multiplayer(guest);
  for (const decline of [true, false]) {
    await button(host, "Create invite");
    const invite = await output(host);
    await guest.mouse.click(660, 295);
    await guest.locator("#br-in").fill(invite);
    await button(guest, "Create reply");
    await host.locator("#br-in").fill(await output(guest));
    await button(host, "Connect");
    await Promise.all([host, guest].map(page => page.locator("#browser-invite").waitFor({ state: "hidden" })));
    console.log("Channels open");
    await waitState(guest, "offer");
    await waitState(host, "lobby 1 0 0");
    assert.equal(await guest.evaluate(() => document.body.dataset.glasnostMod), "base");
    if (decline) {
      await shot(guest, "mod-offer");
      await guest.keyboard.press("Escape");
      await waitState(guest, "multiplayer");
      assert.equal(await guest.evaluate(() => document.body.dataset.glasnostMod), "base");
      await host.mouse.click(540, 630);
      await host.locator("#browser-invite").waitFor();
      console.log("Declined without taking a seat");
    }
  }
  await guest.setViewportSize({ width: 320, height: 600 });
  await shot(guest, "mod-phone");
  await guest.keyboard.press("ArrowDown");
  await frames(guest);
  await guest.keyboard.press("Enter");
  await Promise.all([host, guest].map(page => waitState(page, "lobby 2 0 0")));
  await guest.setViewportSize({ width: 1040, height: 760 });
  await shot(guest, "mod-lobby");
  await guest.mouse.click(825, 630);
  await waitState(host, "lobby 2 1 0");
  if (options) {
    // Invite and Ready can both leave keyboard focus behind. Use the
    // rendered button location, as for the saved-room controls below.
    async function openOptions(page) {
      await frames(page);
      const target = await page.evaluate(() => JSON.parse(document.body.dataset.glasnostFiles).modOptions);
      assert.ok(target, "Mod options button is unavailable");
      await page.mouse.click(...target);
      await waitState(page, "mod-options");
    }
    await openOptions(host);
    // Work backwards from Done past the last Reset to the enum.
    for (const key of ["ArrowUp", "ArrowUp", "ArrowUp", "ArrowRight"])
      await host.keyboard.press(key);
    await waitState(guest, "lobby 2 0 0");
    await host.keyboard.press("Escape");
    await waitState(host, "lobby 2 0 0");
    // Done is the only keyboard stop for a guest.
    await openOptions(guest);
    await shot(guest, "mod-options");
    await guest.keyboard.press("ArrowDown");
    await guest.keyboard.press("Enter");
    await waitState(guest, "lobby 2 0 0");
    await guest.mouse.click(825, 630);
    await waitState(host, "lobby 2 1 0");
  }
  console.log("Guest accepted the room ZIP and is ready");
  await host.mouse.click(825, 630);
  await agreed([host, guest]);
  if (ordered) {
    for (const page of [host, guest]) {
      const hash = await page.evaluate(() => document.body.dataset.glasnostRules);
      assert.match(hash, /^[0-9a-f]{64}$/);
      assert(native.includes("damage 57 rules " + hash), "Expected last patch after reordering");
      assert(!native.includes("damage 61 rules " + hash));
    }
    console.log("Both peers match native rules for the reordered four ZIPs");
  }
  await shot(guest, "mod-game");
  if (resume) return resumeRoom();
  await host.close();
  await waitState(guest, "multiplayer");
  assert.equal(await guest.evaluate(() => document.body.dataset.glasnostMod), "base");
  assert.equal(sockets.length, 0);
}

async function resumeRoom() {
  const wait = (page,state) => page.waitForFunction(value =>
    JSON.parse(document.body.dataset.glasnostFiles).state === value, state);
  const files = page => page.evaluate(() => JSON.parse(document.body.dataset.glasnostFiles));
  async function action(page,name) {
    await frames(page);
    const target = (await files(page)).buttons[name];
    assert.ok(target, name + " is unavailable");
    await page.mouse.click(...target);
  }
  await guest.keyboard.press("Escape");
  await wait(guest,"options");
  await guest.mouse.click(520,425);
  await wait(guest,"files");
  await action(guest,"Include");
  await guest.waitForFunction(() => JSON.parse(document.body.dataset.glasnostFiles).include);
  const [download] = await Promise.all([guest.waitForEvent("download"),action(guest,"Save")]);
  const buffer = fs.readFileSync(await download.path());
  const manifest = JSON.parse(buffer.subarray(44,44+buffer.readUInt32LE(8)));
  if (options) {
    assert.deepEqual(manifest.core.journal.mod_options, [
      { mod_id: "weather", key: "sky", value: { Enum: "wet" } },
      { mod_id: "weather", key: "tickets", value: { Int: 15 } },
      { mod_id: "weather", key: "waves", value: { Bool: false } },
    ]);
  }
  const tick = manifest.core.journal.ticks;
  assert.ok(tick > 0 && manifest.parts.some(p => p.kind === "zip"));
  await Promise.all([guest.close(),host.close()]);
  console.log("Both peers closed after the guest saved at tick",tick);

  [host,guest] = await Promise.all([player(),player()]);
  await load(host);
  await host.keyboard.press("ArrowUp");
  await host.keyboard.press("Enter");
  await wait(host,"files");
  const [picker] = await Promise.all([host.waitForEvent("filechooser"),action(host,"Open")]);
  await picker.setFiles({ name:"game.gsave",buffer,mimeType:"application/octet-stream" });
  await wait(host,"review");
  await action(host,"Host");
  await waitState(host,"multiplayer");
  await shot(host,"resume-host");
  await host.mouse.click(520,295);
  await waitState(host,"sharing");
  await host.keyboard.press("ArrowDown");
  await host.keyboard.press("Enter");
  await host.locator("#browser-invite").waitFor();
  await button(host,"Create invite");
  await load(guest,await output(host));
  await waitState(guest,"multiplayer");
  await guest.mouse.click(660,295);
  await button(guest,"Create reply");
  await host.locator("#br-in").fill(await output(guest));
  await button(host,"Connect");
  await waitState(guest,"offer");
  await shot(guest,"resume-offer");
  await guest.keyboard.press("ArrowDown");
  await guest.keyboard.press("Enter");
  await Promise.all([host,guest].map(page => waitState(page,"lobby 2 0 0")));
  await guest.mouse.click(735,723);
  await waitState(host,"lobby 2 1 0");
  await shot(host,"resume-lobby");
  await host.mouse.click(735,723);
  await agreed([host,guest]);
  for (const page of [host,guest]) {
    const info = await files(page);
    assert.ok(info.tick > tick);
    assert.equal(info.mods,manifest.core.mods.length);
  }
  await shot(guest,"resumed");
  assert.equal(sockets.length,0);
  console.log("The new browser room resumed from disk and agreed on two further checkpoints");
}

// Connect the release web game to the native test's loopback relay.
// Keep a local library mounted during cancellation and the full retry.
async function relayGuest() {
  const [port, code] = process.argv.slice(process.argv.indexOf("--relay-guest") + 1);
  assert.match(port, /^[0-9]{1,5}$/);
  assert.match(code, /^[0-9A-Z]{8}$/);
  const relay = "ws://127.0.0.1:" + port + "/";
  // This fresh test context serves synthetic HTTP responses. Grant the
  // local test origin permission to reach its loopback WebSocket.
  await guest.context().grantPermissions(["local-network-access"], { origin: new URL(root).origin });
  await load(guest, play + "?relay=" + encodeURIComponent(relay));
  await selectMods(guest, [resident(), "Signal-Reach.zip"]);
  await multiplayer(guest);
  await guest.mouse.click(600, 377);
  await guest.keyboard.type(code);
  await frames(guest);
  for (const cancel of [true, false]) {
    await guest.mouse.click(516, 438);
    await waitState(guest, "offer");
    await guest.keyboard.press("ArrowDown");
    await guest.keyboard.press("Enter");
    await guest.waitForFunction(() => {
      const state = document.body.dataset.glasnostRoom || "";
      return state.startsWith("downloading ") && Number(state.split(" ")[1]) >= 30;
    }, null, { timeout: 90000 });
    if (cancel) {
      await shot(guest, "mod-transfer");
      // Wait until the first ZIP actually yielded in a 15 MiB member.
      // The preparation screen also appears before dispatch and after parsing.
      await guest.waitForFunction(() => document.body.dataset.glasnostExpansion === "expanding", null, { timeout: 90000 });
      await guest.keyboard.press("Escape");
      await waitState(guest, "multiplayer");
      await guest.waitForFunction(() => document.body.dataset.glasnostExpansion === "cancelled");
      assert.equal(await guest.evaluate(() => document.body.dataset.glasnostMods), "closed/2");
      console.log("Cancelled during expansion of the first ZIP. Retrying with the local library intact.");
    }
  }
  await guest.waitForFunction(() => document.body.dataset.glasnostRoom === "lobby 2 0 0", null, { timeout: 150000 });
  assert.equal(await guest.evaluate(() => document.body.dataset.glasnostExpansion), "complete");
  await frames(guest);
  await guest.mouse.click(825, 630);
  await agreed([guest]);
  assert.equal(await guest.evaluate(() => document.body.dataset.glasnostMods), "closed/2");
  assert.deepEqual(sockets.map(socket => socket.url()), [relay, relay]);
}

async function manual() {
  await load(host);
  await multiplayer(host);
  await shot(host, "menu");
  await host.mouse.click(375, 295);
  await host.locator("#browser-invite").waitFor();
  assert.equal(await host.locator("#br-short").isVisible(), Boolean(signal));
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
  assert.equal(sockets.length, 0, "manual invites never open signaling sockets");
}

async function shortCodes() {
  if (!live) service = localCodes(endpoint);
  for (const page of [host, guest]) {
    await load(page, signal ? play : play + "?signal=" + encodeURIComponent(endpoint));
    await multiplayer(page);
  }
  await host.mouse.click(375, 295);
  assert((await host.locator("#br-service").innerText()).includes(new URL(endpoint).host));
  await button(host, "Create room code");
  await host.locator("#br-code:visible, #br-status.error").waitFor();
  assert(await host.locator("#br-code").isVisible(), await host.locator("#br-status").innerText());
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
  if (service) {
    assert.deepEqual(service.messages, ["host", "guest"]);
    assert(service.closed(), "signaling ends once the reply has been forwarded");
  } else {
    assert.equal(sockets.length, 2);
    for (const ws of sockets) {
      assert(ws.url().startsWith(endpoint), "the match used the configured Worker");
      if (!ws.isClosed()) await ws.waitForEvent("close", { timeout: 10000 });
    }
    console.log("Both live signaling sockets closed before gameplay");
  }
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
    if (live) assert.equal(sockets.length, 2, "the additional manual invite did not use signaling");
    return;
  }
  if (live) {
    await host.mouse.click(825, 630);
    await agreed([host, guest]);
    assert.equal(sockets.length, 2, "gameplay did not reconnect to signaling");
    return;
  }
  await guest.mouse.click(680, 630);
  await waitState(host, "lobby 1 0 0");
  assert.deepEqual(service.messages, ["host", "guest"]);
  console.log("Short-code peers can ready and leave after signaling stops");
}

try {
  if (mixed) {
    await relayGuest();
  } else if (ordered || resume || process.argv.includes("--mods")) {
    await sharedMod();
  } else {
    if (!process.argv.includes("--codes-only")) {
      await manual();
      host = await player();
    }
    await shortCodes();
  }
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
}
