// SPDX-License-Identifier: GPL-3.0-or-later
// Interactive table of contents, normalized multi-word topic filtering, and scrollspy for docs.

(() => {
  const tocBtn = document.getElementById("docs-toc-toggle");
  const sidebar = document.getElementById("docs-sidebar");
  const filterInput = document.getElementById("docs-filter");
  const filterClear = document.getElementById("docs-filter-clear");
  const filterStatus = document.getElementById("docs-filter-status");
  const sections = [...document.querySelectorAll(".doc-section")];
  const tocLinks = [...document.querySelectorAll(".docs-toc a")];

  const normalize = (s) =>
    String(s ?? "")
      .toLowerCase()
      .replace(/[-_]/g, " ")
      .replace(/[^\p{L}\p{N}\s]/gu, " ")
      .replace(/\s+/g, " ")
      .trim();

  const stem = (w) => (w.length > 3 && w.endsWith("s") && !w.endsWith("ss") ? w.slice(0, -1) : w);

  const SYNONYMS = {
    hotkey: "shortcut key command control",
    keybind: "shortcut key command control",
    keybinding: "shortcut key command control",
    aa: "anti air flak aircraft",
    lan: "multiplayer relay network",
    online: "multiplayer relay network",
    beginner: "first match opening build order",
    tutorial: "first match opening build order",
    voice: "tts audio sound",
    music: "soundtrack audio",
  };

  if (tocBtn && sidebar) {
    tocBtn.addEventListener("click", () => {
      const open = sidebar.classList.toggle("open");
      tocBtn.setAttribute("aria-expanded", String(open));
    });
    tocLinks.forEach((a) =>
      a.addEventListener("click", () => {
        sidebar.classList.remove("open");
        tocBtn.setAttribute("aria-expanded", "false");
      }),
    );
  }

  // Scrollspy active link highlight
  const setActive = (id) => {
    tocLinks.forEach((a) => {
      a.classList.toggle("active", a.getAttribute("href") === `#${id}`);
    });
  };
  const updateScrollspy = () => {
    const visible = sections.filter((s) => !s.hidden);
    if (visible.length === 0) return;
    let active = visible[0];
    for (const sec of visible) {
      if (sec.getBoundingClientRect().top <= 150) {
        active = sec;
      }
    }
    setActive(active.id);
  };

  // Precompute normalized section text for fast fuzzy filtering
  const sectionText = new Map(
    sections.map((sec) => {
      const keywords = sec.dataset.keywords || "";
      const norm = normalize(`${sec.innerText} ${keywords}`);
      return [sec, norm];
    }),
  );

  const applyFilter = () => {
    const raw = filterInput?.value.trim() ?? "";
    const tokens = normalize(raw)
      .split(" ")
      .filter(Boolean)
      .map(stem);

    if (filterClear) filterClear.hidden = raw.length === 0;

    let shown = 0;
    sections.forEach((sec) => {
      const hay = sectionText.get(sec) ?? "";
      const match =
        tokens.length === 0 ||
        tokens.every((tok) => {
          if (hay.includes(tok)) return true;
          const alts = SYNONYMS[tok];
          return alts ? alts.split(" ").some((a) => hay.includes(a)) : false;
        });
      sec.hidden = !match;
      if (match) shown++;
      const link = tocLinks.find((a) => a.getAttribute("href") === `#${sec.id}`);
      if (link?.parentElement) link.parentElement.hidden = !match;
    });

    if (filterStatus) {
      if (tokens.length === 0) {
        filterStatus.style.display = "none";
      } else {
        filterStatus.style.display = "block";
        filterStatus.textContent =
          shown > 0
            ? `Showing ${shown} of ${sections.length} matching documentation sections`
            : `No documentation sections matched “${raw}”`;
      }
    }
    updateScrollspy();
  };

  filterInput?.addEventListener("input", () => {
    applyFilter();
    if (!window.matchMedia("(max-width: 1024px)").matches) {
      const firstVisible = sections.find((s) => !s.hidden);
      if (firstVisible && firstVisible.getBoundingClientRect().top < 0) {
        firstVisible.scrollIntoView({ behavior: "instant", block: "start" });
      }
    }
  });
  filterClear?.addEventListener("click", () => {
    if (!filterInput) return;
    filterInput.value = "";
    applyFilter();
    filterInput.focus();
  });

  // If the user clicks an anchor (e.g. footer #provenance) whose section is
  // currently hidden by an active topic filter, clear the filter so the link
  // lands cleanly on the requested section.
  const ensureHashTargetVisible = () => {
    const id = location.hash.slice(1);
    if (!id) return;
    const target = document.getElementById(id);
    if (target && target.hidden && filterInput) {
      filterInput.value = "";
      applyFilter();
      requestAnimationFrame(() => target.scrollIntoView({ behavior: "instant", block: "start" }));
    }
  };
  document.addEventListener("click", (ev) => {
    const a = ev.target.closest?.('a[href^="#"]');
    if (!a) return;
    const id = a.getAttribute("href").slice(1);
    const target = id ? document.getElementById(id) : null;
    if (target && target.hidden && filterInput) {
      filterInput.value = "";
      applyFilter();
    }
  });

  if (sections.length > 0) {
    let ticking = false;
    window.addEventListener(
      "scroll",
      () => {
        if (ticking) return;
        ticking = true;
        requestAnimationFrame(() => {
          ticking = false;
          updateScrollspy();
        });
      },
      { passive: true },
    );
    window.addEventListener("hashchange", () => {
      ensureHashTargetVisible();
      updateScrollspy();
    });
    updateScrollspy();
  }
})();
