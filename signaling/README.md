# Optional one-time browser room codes

The [browser room](../docs/multiplayer.md#browser-rooms) works without this service. A private invite and reply work on an unconfigured Pages build.

For short codes, the Worker routes each random eight-character code to one Durable Object. Two WebSockets carry a single WebRTC offer and reply, then close. Each connection description is limited to 32 KiB. The host keeps the offer until a guest arrives. The object keeps the phase and expiry on the socket and schedules a three-minute alarm. It stores no player list, game state, invite or reply in a database. The service can see the connection descriptions and the clients' addresses. Use a service you trust and share each code with one person.

## Local checks

From the repository root, `node web-tests/signaling.mjs` exercises the protocol in memory. After `cargo xtask site` and the normal [browser test setup](../docs/web.md), `node web-tests/browser-rooms.mjs` runs the game with two real WebRTC endpoints. It intercepts the optional signaling sockets locally. These checks require no Cloudflare account.

## Connecting a deployment

The [Worker configuration](wrangler.jsonc) is separate from the site workflow. Review the space-separated `ALLOWED_ORIGINS` list before publishing. Each entry is an exact page origin, without a path or trailing slash. The example allows the project's GitHub Pages origin. Origin filtering checks the browser origin. It cannot authenticate players. Treat the codes like temporary invitations. Set appropriate request limits on a public deployment.

With a Cloudflare account and Wrangler configured, run `npx wrangler deploy` in this directory. The configuration creates the SQLite-backed Durable Object binding. For a local Worker, use `npx wrangler dev --var ALLOWED_ORIGINS:http://127.0.0.1:8000` and serve the site at that same origin. Check the actual ports printed by both tools.

### GitHub Pages

To offer room codes at the regular play URL, add a repository **variable** named `GLASNOST_SIGNAL_URL` under **Settings → Secrets and variables → Actions → Variables**. Use the Worker address with the `wss://` scheme, for example `wss://glasnost-room-codes.example.workers.dev/`. The Site workflow writes this public base URL into `site.json`. Leave out credentials, query parameters, fragments and the per-room path. Publish the site again after changing or deleting the variable. No Cloudflare credentials go into GitHub.

To try a different service on both devices, open `/glasnost/play/?signal=wss://rooms.example.org/`. The only plain `ws://` option is a loopback service from an HTTP page for local development. Use `?signal=off` to hide codes. An unconfigured build still supports manual invites.

On the host, select **Create room code**. On the guest, enter the code under **Join by invite**. The browser only contacts the service when a player creates or joins a code. Once the guest has joined, shutting down signaling must leave the match running.

### Test a deployed Worker before publishing Pages

From the repository root, with the [browser test prerequisites](../docs/web.md#browser-lane-tests) installed, substitute your Worker address and run

```sh
cargo xtask site
GLASNOST_SIGNAL_URL=wss://glasnost-room-codes.example.workers.dev/ node xtask/site-signal.mjs
node web-tests/browser-rooms.mjs --codes-only --live
```

The test loads local build files at the project's Pages origin in two fresh Chromium contexts. It sends real connection details to the configured Worker, waits for both WebSockets to close, then plays a WebRTC match. CI uses an in-memory service and never passes `--live`.

If the service cannot be reached, exchange a manual link and reply. If WebRTC cannot connect, check the players' ICE settings. The Worker does not relay game traffic or provide STUN or TURN.
