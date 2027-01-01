// Browser fetch() bridge for remote mod catalog feeds and digest-pinned mod ZIPs.
// Enforces strict size caps, timeouts, a no-redirect policy, and immediate cancellation.

const active = new Map();

export function abortFetch(id) {
  const entry = active.get(id);
  if (!entry) return;
  active.delete(id);
  try {
    entry.controller.abort();
  } catch {
    // ignore
  }
}

export async function fetchBytes(id, url, maxBytes, timeoutMs, accept) {
  if (typeof url !== "string" || url.length === 0) {
    return { ok: false, kind: "invalid_url", message: "URL must be a non-empty string." };
  }
  if (!Number.isFinite(maxBytes) || maxBytes <= 0) {
    return { ok: false, kind: "too_large" };
  }
  if (typeof fetch !== "function") {
    return { ok: false, kind: "cors", message: "fetch API is unavailable." };
  }

  if (active.has(id)) {
    abortFetch(id);
  }

  const controller = new AbortController();
  const entry = { controller, timedOut: false };
  active.set(id, entry);

  const clampedTimeout = Number.isFinite(timeoutMs) ? Math.max(100, timeoutMs | 0) : 15000;
  const timer = setTimeout(() => {
    entry.timedOut = true;
    try {
      controller.abort();
    } catch {
      // ignore
    }
  }, clampedTimeout);

  try {
    const response = await fetch(url, {
      method: "GET",
      mode: "cors",
      credentials: "omit",
      redirect: "error",
      headers: accept ? { Accept: accept } : undefined,
      signal: controller.signal,
    });

    if (response.redirected || response.type === "opaqueredirect") {
      try {
        controller.abort();
      } catch {
        // ignore
      }
      return { ok: false, kind: "redirect" };
    }

    if (!response.ok) {
      try {
        response.body?.cancel?.().catch(() => {});
      } catch {
        // ignore
      }
      return { ok: false, kind: "http", status: response.status };
    }

    const contentLength = response.headers?.get("content-length");
    if (typeof contentLength === "string") {
      const trimmed = contentLength.trim();
      if (/^\d+$/.test(trimmed)) {
        const declared = Number(trimmed);
        if (Number.isFinite(declared) && declared > maxBytes) {
          try {
            controller.abort();
          } catch {
            // ignore
          }
          return { ok: false, kind: "too_large" };
        }
      }
    }

    if (response.body && typeof response.body.getReader === "function") {
      const reader = response.body.getReader();
      const chunks = [];
      let total = 0;
      try {
        while (true) {
          const { done, value } = await reader.read();
          if (done) break;
          if (!value || value.byteLength === 0) continue;
          const chunk =
            value instanceof Uint8Array
              ? value
              : new Uint8Array(value.buffer, value.byteOffset, value.byteLength);
          if (total + chunk.byteLength > maxBytes) {
            try {
              await reader.cancel();
            } catch {
              // ignore
            }
            try {
              controller.abort();
            } catch {
              // ignore
            }
            return { ok: false, kind: "too_large" };
          }
          chunks.push(chunk);
          total += chunk.byteLength;
        }
      } finally {
        try {
          reader.releaseLock();
        } catch {
          // ignore
        }
      }
      const out = new Uint8Array(total);
      let offset = 0;
      for (const chunk of chunks) {
        out.set(chunk, offset);
        offset += chunk.byteLength;
      }
      return { ok: true, bytes: out };
    }

    const buf = await response.arrayBuffer();
    if (buf.byteLength > maxBytes) {
      return { ok: false, kind: "too_large" };
    }
    return { ok: true, bytes: new Uint8Array(buf) };
  } catch (err) {
    if (controller.signal.aborted || err?.name === "AbortError") {
      return { ok: false, kind: entry.timedOut ? "timeout" : "cancelled" };
    }
    return {
      ok: false,
      kind: "cors",
      message: String(err?.message ?? err ?? "network error"),
    };
  } finally {
    clearTimeout(timer);
    if (active.get(id) === entry) {
      active.delete(id);
    }
  }
}
