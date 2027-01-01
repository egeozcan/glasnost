// Persistent browser storage for the local mod library and profiles.
// Uses IndexedDB ("glasnost-mods") with object stores "meta" and "zips".
// Distinguishes a clean empty store from read failures and enforces
// optimistic concurrency across browser tabs.

const DB_NAME = "glasnost-mods";
const DB_VERSION = 1;
const STORE_META = "meta";
const STORE_ZIPS = "zips";
const META_KEY = "state";
const SHA256_RE = /^[0-9a-f]{64}$/;
const MAX_STATE_BYTES = 256 * 1024;
const LOCAL_MAX_MODS = 32;
const MAX_BYTES = 64 * 1024 * 1024;
const LOCAL_MAX_BYTES = 256 * 1024 * 1024;

let writeQueue = Promise.resolve();
// undefined = not yet loaded, null = confirmed empty store, string = last loaded/saved stateJson.
let tabBaseState = undefined;
const textEncoder = new TextEncoder();

function utf8ByteLength(str) {
  if (str.length > MAX_STATE_BYTES) {
    return MAX_STATE_BYTES + 1;
  }
  return textEncoder.encode(str).byteLength;
}

function openDb() {
  if (typeof indexedDB === "undefined") {
    return Promise.resolve(null);
  }
  return new Promise((resolve) => {
    let req;
    try {
      req = indexedDB.open(DB_NAME, DB_VERSION);
    } catch {
      resolve(null);
      return;
    }
    req.onupgradeneeded = () => {
      const db = req.result;
      if (!db.objectStoreNames.contains(STORE_META)) {
        db.createObjectStore(STORE_META);
      }
      if (!db.objectStoreNames.contains(STORE_ZIPS)) {
        db.createObjectStore(STORE_ZIPS);
      }
    };
    req.onsuccess = () => resolve(req.result);
    req.onerror = () => resolve(null);
    req.onblocked = () => resolve(null);
  });
}

function idbReq(request) {
  return new Promise((resolve, reject) => {
    request.onsuccess = () => resolve(request.result);
    request.onerror = () => reject(request.error ?? new Error("IndexedDB request failed"));
  });
}

function txDone(tx) {
  return new Promise((resolve, reject) => {
    tx.oncomplete = () => resolve();
    tx.onerror = () => reject(tx.error ?? new Error("IndexedDB transaction failed"));
    tx.onabort = () => reject(tx.error ?? new Error("IndexedDB transaction aborted"));
  });
}

async function doLoad() {
  if (typeof indexedDB === "undefined") {
    return { error: "IndexedDB is unavailable or blocked." };
  }
  const db = await openDb();
  if (!db) {
    return { error: "IndexedDB is unavailable or blocked." };
  }
  try {
    const tx = db.transaction([STORE_META, STORE_ZIPS], "readonly");
    const done = txDone(tx);
    done.catch(() => {});
    const metaStore = tx.objectStore(STORE_META);
    const zipStore = tx.objectStore(STORE_ZIPS);
    const state = await idbReq(metaStore.get(META_KEY));
    if (state === undefined) {
      await done;
      tabBaseState = null;
      return null;
    }
    if (typeof state !== "string" || utf8ByteLength(state) > MAX_STATE_BYTES) {
      await done.catch(() => {});
      return { error: "Saved mod metadata is corrupt or exceeds size limit." };
    }
    const keys = new Set();
    try {
      const parsed = JSON.parse(state);
      if (Array.isArray(parsed?.entries) && parsed.entries.length <= LOCAL_MAX_MODS) {
        for (const e of parsed.entries) {
          if (typeof e?.sha256 === "string" && SHA256_RE.test(e.sha256)) {
            keys.add(e.sha256);
            if (keys.size >= LOCAL_MAX_MODS) break;
          }
        }
      }
    } catch {
      // Let Rust's strict parser report and handle corrupt JSON cleanly.
    }
    const zipKeys = [];
    const zipBlobs = [];
    let totalBytes = 0;
    for (const sha of keys) {
      let raw;
      try {
        raw = await idbReq(zipStore.get(sha));
      } catch {
        await done.catch(() => {});
        return { error: "Could not read saved mod archives from IndexedDB." };
      }
      const blob =
        raw instanceof Uint8Array
          ? raw
          : raw instanceof ArrayBuffer
            ? new Uint8Array(raw)
            : null;
      if (!blob) continue;
      if (blob.byteLength > MAX_BYTES) continue;
      if (totalBytes + blob.byteLength > LOCAL_MAX_BYTES) continue;
      totalBytes += blob.byteLength;
      zipKeys.push(sha);
      zipBlobs.push(blob);
    }
    await done;
    tabBaseState = state;
    return { state, zipKeys, zipBlobs };
  } catch (err) {
    return { error: String(err?.message ?? err ?? "IndexedDB read failed") };
  } finally {
    try {
      db.close();
    } catch {
      // ignore
    }
  }
}

export function load() {
  const run = () => doLoad();
  const result = writeQueue.then(run, run);
  writeQueue = result.then(
    () => {},
    () => {},
  );
  return result;
}

export function save(stateJson, zipKeys, zipBlobs, keepKeys) {
  const run = async () => {
    if (typeof stateJson !== "string" || utf8ByteLength(stateJson) > MAX_STATE_BYTES) {
      return "error";
    }
    const db = await openDb();
    if (!db) return "error";
    try {
      const tx = db.transaction([STORE_META, STORE_ZIPS], "readwrite");
      const done = txDone(tx);
      done.catch(() => {});
      const metaStore = tx.objectStore(STORE_META);
      const zipStore = tx.objectStore(STORE_ZIPS);
      const rawCurrent = await idbReq(metaStore.get(META_KEY));
      const current =
        typeof rawCurrent === "string"
          ? rawCurrent
          : rawCurrent === undefined
            ? null
            : Symbol("invalid");
      if (tabBaseState === undefined || current !== tabBaseState) {
        try {
          tx.abort();
        } catch {
          // ignore if transaction already finishing/aborted
        }
        await done.catch(() => {});
        return "conflict";
      }
      const existing = await idbReq(zipStore.getAllKeys());
      const existingSet = new Set();
      for (const key of existing) {
        if (typeof key === "string" && SHA256_RE.test(key)) {
          existingSet.add(key);
        }
      }
      const count = Math.min(zipKeys.length, zipBlobs.length, LOCAL_MAX_MODS);
      for (let i = 0; i < count; i++) {
        const sha = zipKeys[i];
        const blob = zipBlobs[i];
        if (
          typeof sha === "string" &&
          SHA256_RE.test(sha) &&
          blob instanceof Uint8Array &&
          blob.byteLength <= MAX_BYTES
        ) {
          zipStore.put(blob, sha);
          existingSet.add(sha);
        }
      }
      const keep = new Set();
      for (const k of keepKeys) {
        if (typeof k === "string" && SHA256_RE.test(k)) {
          keep.add(k);
        }
      }
      for (const k of keep) {
        if (!existingSet.has(k)) {
          try {
            tx.abort();
          } catch {
            // ignore if transaction already finishing/aborted
          }
          await done.catch(() => {});
          return "missing";
        }
      }
      metaStore.put(stateJson, META_KEY);
      for (const key of existingSet) {
        if (!keep.has(key)) {
          zipStore.delete(key);
        }
      }
      await done;
      tabBaseState = stateJson;
      return "ok";
    } catch {
      // Graceful error return when storage is blocked or quota is exceeded.
      return "error";
    } finally {
      try {
        db.close();
      } catch {
        // ignore
      }
    }
  };
  const result = writeQueue.then(run, run);
  writeQueue = result.then(
    () => {},
    () => {},
  );
  return result;
}
