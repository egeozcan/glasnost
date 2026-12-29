// Optional public configuration for a static Pages build. Run after
// cargo xtask site. Keep the URL out of the hashed client and invite links.
import { readFileSync, writeFileSync } from "node:fs";
import { signalBase } from "../web/browser-signal.js";

const file = new URL("../dist/site/site.json", import.meta.url);
const site = JSON.parse(readFileSync(file, "utf8"));
const value = process.env.GLASNOST_SIGNAL_URL?.trim();
if (value) {
  const url = signalBase(value);
  if (!url) throw Error("GLASNOST_SIGNAL_URL must be a public wss:// base URL without credentials, query or fragment");
  site.signal = url.href;
} else {
  delete site.signal;
}
writeFileSync(file, JSON.stringify(site, null, 2) + "\n");
