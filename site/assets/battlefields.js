// SPDX-License-Identifier: GPL-3.0-or-later
// Interactive Free Pack Battlefields Atlas & Soundtrack controller.

(() => {
  const esc = (s) =>
    String(s ?? "")
      .replaceAll("&", "&amp;")
      .replaceAll("<", "&lt;")
      .replaceAll(">", "&gt;")
      .replaceAll('"', "&quot;");

  const normalize = (s) =>
    String(s ?? "")
      .toLowerCase()
      .replace(/[-_]/g, " ")
      .replace(/[^\p{L}\p{N}\s]/gu, " ")
      .replace(/\s+/g, " ")
      .trim();

  const stem = (w) => (w.length > 3 && w.endsWith("s") && !w.endsWith("ss") ? w.slice(0, -1) : w);

  const state = {
    catalog: null,
    players: "ALL",
    theater: "ALL",
    series: "ALL",
    query: "",
    activeMapFile: null,
  };

  const matchesQuery = (m, rawQuery) => {
    const tokens = normalize(rawQuery)
      .split(" ")
      .filter(Boolean)
      .map(stem);
    if (tokens.length === 0) return true;
    const hay = normalize(
      [
        m.name,
        m.file,
        m.theater,
        `${m.players}p`,
        `${m.players} player`,
        `${m.width}x${m.height}`,
        m.authored ? "authored atlas symmetric renewable" : "classic",
        ...(m.features || []),
        (m.features || []).includes("Water") ? "naval sea lake river canal" : "",
        m.opening,
      ].join(" "),
    );
    return tokens.every((tok) => hay.includes(tok));
  };

  const filterMaps = (overrides = {}) => {
    const players = overrides.players ?? state.players;
    const theater = overrides.theater ?? state.theater;
    const series = overrides.series ?? state.series;
    const query = overrides.query ?? state.query;
    return state.catalog.maps.filter((m) => {
      if (players !== "ALL" && String(m.players) !== players) return false;
      if (theater !== "ALL" && m.theater !== theater) return false;
      if (series === "authored" && !m.authored) return false;
      if (series === "classic" && m.authored) return false;
      return matchesQuery(m, query);
    });
  };

  const hasExplicitFilters = () =>
    state.players !== "ALL" ||
    state.theater !== "ALL" ||
    state.series !== "ALL" ||
    state.query.trim().length > 0;

  const syncUrl = ({ hashOverride } = {}) => {
    const p = new URLSearchParams();
    if (state.players !== "ALL") p.set("players", state.players);
    if (state.theater !== "ALL") p.set("theater", state.theater);
    if (state.series !== "ALL") p.set("series", state.series);
    if (state.query.trim()) p.set("q", state.query.trim());
    if (state.activeMapFile) p.set("map", state.activeMapFile);
    const qs = p.toString();
    let nextHash = location.hash;
    if (hashOverride !== undefined) {
      nextHash = hashOverride;
    } else if (hasExplicitFilters() && nextHash.toLowerCase() === "#soundtrack") {
      nextHash = "#atlas";
    }
    const next = `${location.pathname}${qs ? `?${qs}` : ""}${nextHash}`;
    history.replaceState(null, "", next);
  };

  const isMobileViewport = () => window.matchMedia("(max-width: 760px)").matches;

  const scrollAtlasIntoViewIfBelow = () => {
    if (isMobileViewport()) return;
    const grid = document.getElementById("maps-grid");
    const bar = document.getElementById("map-filter-bar");
    if (!grid) return;
    const stickyOffset = 64 + (bar ? bar.offsetHeight : 0) + 16;
    const gridTop = grid.getBoundingClientRect().top;
    if (gridTop < stickyOffset - 12) {
      const targetY = window.scrollY + gridTop - stickyOffset;
      window.scrollTo({ top: Math.max(0, targetY), behavior: "instant" });
    }
  };

  const syncPillStates = () => {
    document.querySelectorAll("#map-player-filters .filter-pill").forEach((btn) => {
      const val = btn.dataset.players;
      const active = val === state.players;
      const count = filterMaps({ players: val }).length;
      const baseLabel = val === "ALL" ? "All Players" : `${val}P`;
      btn.textContent = `${baseLabel} (${count})`;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-pressed", String(active));
      btn.disabled = !active && count === 0;
    });

    document.querySelectorAll("#map-theater-filters .filter-pill").forEach((btn) => {
      const val = btn.dataset.theater;
      const active = val === state.theater;
      const count = filterMaps({ theater: val }).length;
      const baseLabel = val === "ALL" ? "All Theaters" : val;
      btn.textContent = `${baseLabel} (${count})`;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-pressed", String(active));
      btn.disabled = !active && count === 0;
    });

    document.querySelectorAll("#map-series-filters .filter-pill").forEach((btn) => {
      const val = btn.dataset.series;
      const active = val === state.series;
      const count = filterMaps({ series: val }).length;
      const labels = { ALL: "All Series", authored: "Authored Atlas", classic: "Classic" };
      btn.textContent = `${labels[val]} (${count})`;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-pressed", String(active));
      btn.disabled = !active && count === 0;
    });
  };

  const renderMaps = ({ scrollOnChange = false } = {}) => {
    const list = filterMaps();
    syncPillStates();

    const countEl = document.getElementById("maps-count");
    if (countEl) countEl.textContent = `Showing ${list.length} of ${state.catalog.maps.length} battlefields`;
    const badge = document.getElementById("map-filter-badge");
    if (badge) badge.textContent = `${list.length} of ${state.catalog.maps.length} ▾`;
    const mStatus = document.getElementById("map-mobile-status");
    if (mStatus) mStatus.textContent = `${list.length} of ${state.catalog.maps.length} matching`;
    const mApply = document.getElementById("map-mobile-apply");
    if (mApply) mApply.textContent = `Show ${list.length} ${list.length === 1 ? "map" : "maps"} ↓`;

    const grid = document.getElementById("maps-grid");
    if (list.length === 0) {
      grid.innerHTML = `<div class="callout" style="grid-column: 1 / -1;"><strong>No matching battlefields.</strong><p>Reset filters or broaden your search query.</p></div>`;
      if (scrollOnChange) scrollAtlasIntoViewIfBelow();
      return;
    }

    grid.innerHTML = list
      .map((m) => {
        const featChips = (m.features || [])
          .filter((f) => f !== "Renewable Ore")
          .slice(0, 3)
          .map((f) => `<span class="chip">${esc(f)}</span>`)
          .join("");
        return `
        <button type="button" class="map-card" data-open-map="${esc(m.file)}">
          <div class="map-thumb">
            <img src="../assets/${esc(m.image)}" alt="${esc(m.name)} (${m.players} players, ${esc(m.theater)})" loading="lazy">
            <div class="map-badges">
              <span class="chip chip-amber">${m.players} Players</span>
              <span class="chip">${esc(m.theater)}</span>
            </div>
          </div>
          <div class="map-body">
            <h3>${esc(m.name)} <span class="map-size">${m.width}×${m.height}</span></h3>
            <p>${esc(m.opening)}</p>
            <div class="roster-traits" style="margin-top: 6px;">
              <span class="chip ${m.authored ? "chip-choir" : ""}">${m.authored ? "Authored Atlas" : "Classic Map"}</span>
              ${featChips}
            </div>
          </div>
        </button>`;
      })
      .join("");

    grid.querySelectorAll("[data-open-map]").forEach((btn) => {
      btn.addEventListener("click", () => openMapDialog(btn.dataset.openMap));
    });

    if (scrollOnChange) scrollAtlasIntoViewIfBelow();
  };

  const renderSoundtrack = () => {
    const tbody = document.getElementById("soundtrack-body");
    tbody.innerHTML = state.catalog.soundtrack
      .map(
        (t) => `
        <tr>
          <td class="track-num"><code>${String(t.track).padStart(2, "0")}</code></td>
          <td class="track-title"><strong>${esc(t.title)}</strong></td>
          <td class="track-ctx">${esc(t.context)}</td>
          <td class="track-action">
            <button type="button" class="audio-btn" data-track-audio="../assets/${esc(t.audio)}" aria-pressed="false" aria-label="Preview ${esc(t.title)}">▶ Preview (6s)</button>
          </td>
        </tr>`,
      )
      .join("");

    tbody.querySelectorAll("[data-track-audio]").forEach((btn) => {
      btn.addEventListener("click", () => {
        window.glasnostAudio?.toggle(btn.dataset.trackAudio, btn, "■ Stop");
      });
    });
  };

  // ── Map Lightbox Dialog ────────────────────────────────────────────────────
  const mapDialog = document.getElementById("map-dialog");

  const openMapDialog = (file) => {
    const m = state.catalog.maps.find((x) => x.file.toLowerCase() === String(file).toLowerCase());
    if (!m || !mapDialog) return;
    state.activeMapFile = m.file;
    syncUrl();

    document.getElementById("map-dialog-kicker").textContent = `${m.players} Players · ${m.theater} · ${m.authored ? "Authored Atlas" : "Classic Free Pack"}`;
    document.getElementById("map-dialog-title").textContent = m.name;

    const guarantee = m.authored
      ? "Verified symmetric starting ore within 18 cells, renewable ore lodes, and a 3-cell-wide land route between start positions."
      : "Classic Free Pack battlefield layout with unique chokepoints, urban corridors, or naval coastlines.";

    const featuresHtml =
      m.features && m.features.length > 0
        ? `<div class="roster-traits">${m.features.map((f) => `<span class="chip chip-amber">${esc(f)}</span>`).join("")}</div>`
        : "";

    document.getElementById("map-dialog-body").innerHTML = `
      <div class="map-dialog-preview">
        <img src="../assets/${esc(m.image)}" alt="${esc(m.name)} full battlefield preview">
      </div>
      <div class="map-legend" style="margin-bottom: 0;">
        <span class="legend-item"><span class="legend-beacon" aria-hidden="true"></span>Start</span>
        <span class="legend-item"><span class="legend-swatch" style="background: #ebad2e;" aria-hidden="true"></span>Ore</span>
        <span class="legend-item"><span class="legend-swatch" style="background: #9e85f2;" aria-hidden="true"></span>Gems</span>
        <span class="legend-item"><span class="legend-swatch" style="background: #1f4d7a;" aria-hidden="true"></span>Water</span>
        <span class="legend-item"><span class="legend-swatch" style="background: #d8ccb0;" aria-hidden="true"></span>Roads &amp; Structures</span>
      </div>
      <div class="dialog-stats">
        <div class="dialog-stat"><span>Players</span><strong>${m.players}</strong></div>
        <div class="dialog-stat"><span>Theater</span><strong>${esc(m.theater)}</strong></div>
        <div class="dialog-stat"><span>Map Size</span><strong>${m.width} × ${m.height}</strong></div>
      </div>
      ${featuresHtml}
      <p style="margin: 0; color: var(--ink-primary);"><strong>Opening Note:</strong> ${esc(m.opening)}</p>
      <p style="margin: 0; font-size: 13.5px; color: var(--ink-secondary);">${esc(guarantee)}</p>
      <div style="display: flex; flex-wrap: wrap; gap: 10px;">
        <a class="btn btn-primary btn-sm" href="../play/">Open Game (Choose ${esc(m.name)} in Skirmish) →</a>
        <a class="btn btn-secondary btn-sm" href="../docs/#first-match">Opening Build Order Guide</a>
      </div>
    `;

    mapDialog.showModal();
  };

  const closeMapDialog = () => {
    if (!mapDialog) return;
    mapDialog.close();
    state.activeMapFile = null;
    syncUrl();
  };

  document.getElementById("map-dialog-close")?.addEventListener("click", closeMapDialog);
  mapDialog?.addEventListener("cancel", () => {
    state.activeMapFile = null;
    syncUrl();
  });
  mapDialog?.addEventListener("click", (ev) => {
    if (ev.target === mapDialog) closeMapDialog();
  });

  const copyCurrentUrl = async (btn) => {
    try {
      await navigator.clipboard.writeText(location.href);
      const prev = btn.textContent;
      btn.textContent = "Link Copied";
      setTimeout(() => {
        btn.textContent = prev;
      }, 1500);
    } catch {
      btn.textContent = "Copy from URL bar";
    }
  };

  document.getElementById("map-dialog-copy")?.addEventListener("click", (e) => {
    syncUrl({ hashOverride: "#atlas" });
    copyCurrentUrl(e.currentTarget);
  });
  document.getElementById("map-copy-link")?.addEventListener("click", (e) => {
    syncUrl({ hashOverride: "#atlas" });
    copyCurrentUrl(e.currentTarget);
  });

  // Mobile filter toggle & explicit "Show results" action
  const filterToggle = document.getElementById("map-filter-toggle");
  const filterBar = document.getElementById("map-filter-bar");
  filterToggle?.addEventListener("click", () => {
    const open = filterBar.classList.toggle("open");
    filterToggle.setAttribute("aria-expanded", String(open));
  });
  document.getElementById("map-mobile-apply")?.addEventListener("click", () => {
    filterBar?.classList.remove("open");
    filterToggle?.setAttribute("aria-expanded", "false");
    filterToggle?.scrollIntoView({ behavior: "instant", block: "start" });
  });

  const bindEvents = () => {
    const onMapFilterChange = () => {
      syncUrl({ hashOverride: "#atlas" });
      renderMaps({ scrollOnChange: true });
    };

    document.querySelectorAll("#map-player-filters .filter-pill").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.players = btn.dataset.players;
        onMapFilterChange();
      });
    });

    document.querySelectorAll("#map-theater-filters .filter-pill").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.theater = btn.dataset.theater;
        onMapFilterChange();
      });
    });

    document.querySelectorAll("#map-series-filters .filter-pill").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.series = btn.dataset.series;
        onMapFilterChange();
      });
    });

    document.getElementById("map-search")?.addEventListener("input", (e) => {
      state.query = e.target.value;
      onMapFilterChange();
    });

    document.getElementById("map-reset")?.addEventListener("click", () => {
      state.players = "ALL";
      state.theater = "ALL";
      state.series = "ALL";
      state.query = "";
      const input = document.getElementById("map-search");
      if (input) input.value = "";
      onMapFilterChange();
    });
  };

  const applyInitialQueryAndHash = () => {
    const p = new URLSearchParams(location.search);
    if (p.has("players")) state.players = p.get("players");
    if (p.has("theater")) state.theater = p.get("theater");
    if (p.has("series")) state.series = p.get("series");
    if (p.has("q")) {
      state.query = p.get("q");
      const input = document.getElementById("map-search");
      if (input) input.value = state.query;
    }
    renderMaps();
    if (p.has("map")) {
      openMapDialog(p.get("map"));
    }
    const targetId =
      hasExplicitFilters() && location.hash.toLowerCase() === "#soundtrack"
        ? "atlas"
        : location.hash
          ? location.hash.slice(1)
          : hasExplicitFilters()
            ? "atlas"
            : null;
    if (targetId) {
      const target = document.getElementById(targetId);
      if (target) {
        // Double-RAF guarantees 28 map cards have committed their fixed-ratio
        // layout before jumping, even on narrow 320px viewports.
        requestAnimationFrame(() =>
          requestAnimationFrame(() => target.scrollIntoView({ behavior: "instant", block: "start" })),
        );
      }
    }
  };

  fetch(new URL("../assets/catalog.json", document.baseURI))
    .then((r) => {
      if (!r.ok) throw new Error(`catalog HTTP ${r.status}`);
      return r.json();
    })
    .then((catalog) => {
      state.catalog = catalog;
      bindEvents();
      renderSoundtrack();
      applyInitialQueryAndHash();
    })
    .catch((err) => {
      const grid = document.getElementById("maps-grid");
      if (grid) grid.innerHTML = `<div class="callout" style="grid-column: 1 / -1;"><strong>Could not load the battlefield atlas (${esc(err.message)}).</strong></div>`;
    });
})();
