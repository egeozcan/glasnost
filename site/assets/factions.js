// SPDX-License-Identifier: GPL-3.0-or-later
// Interactive Free Pack Field Manual controller.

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

  const SIDE_NAMES = {
    ME: "Meridian Compact",
    KI: "Kiln Combine",
    VC: "Verdant Choir",
    NE: "Neutral Tech",
  };

  const SIDE_SLUGS = {
    ME: "meridian",
    KI: "kiln",
    VC: "choir",
  };

  const SIDE_SHORT = {
    ALL: "All Sides",
    ME: "Meridian",
    KI: "Kiln",
    VC: "Choir",
    NE: "Neutral Tech",
  };

  const CAT_LABELS = {
    ALL: "All Types",
    infantry: "Infantry",
    vehicle: "Vehicles",
    naval: "Naval & Amphib",
    aircraft: "Aircraft",
    base: "Base Buildings",
    defense: "Defenses & Walls",
    superweapon_building: "Superweapon Facilities",
  };

  const TARGET_LABELS = {
    ALL: "Any Target",
    ground: "Hits Ground",
    air: "Hits Air (AA)",
  };

  const SIDE_CHIP = {
    ME: "chip-meridian",
    KI: "chip-kiln",
    VC: "chip-choir",
    NE: "chip-amber",
  };

  const FLAGSHIP_BY_SIDE = {
    ME: "MEHALO",
    KI: "KIANVIL",
    VC: "VCBEHEM",
  };

  const UNIT_ROLE_ORDER = [
    ["line_infantry", "Line Infantry"],
    ["anti_armor_infantry", "Anti-Armor / AA"],
    ["engineer", "Engineer"],
    ["heavy_infantry", "Specialist Infantry"],
    ["hero", "Hero Commando"],
    ["mcv", "Base Vehicle (MCV)"],
    ["harvester", "Ore Harvester"],
    ["light_armor", "Assault Tank"],
    ["heavy_armor", "Heavy Armor"],
    ["anti_air_vehicle", "Anti-Air Vehicle"],
    ["artillery", "Long-Range Siege"],
    ["transport", "Amphib Transport"],
    ["hover_flyer", "Airborne Raider"],
    ["destroyer", "Naval Escort"],
    ["capital_ship", "Capital Warship"],
    ["strike_aircraft", "Strike Aircraft"],
  ];

  const BLD_ROLE_ORDER = [
    ["yard", "Construction Yard"],
    ["power", "Power Generator"],
    ["refinery", "Ore Refinery"],
    ["barracks", "Barracks"],
    ["factory", "Vehicle Factory"],
    ["radar", "Radar Station"],
    ["lab", "Tech Center"],
    ["pad", "Aircraft Pad"],
    ["dock", "Naval Yard"],
    ["depot", "Repair Bay"],
    ["gun_defense", "Base Turret"],
    ["aa_defense", "Anti-Air Turret"],
    ["heavy_defense", "Heavy Defense"],
    ["strike_super", "Strike Facility"],
    ["support_super", "Support Facility"],
    ["mint", "Ore Purifier"],
    ["wall", "Perimeter Wall"],
  ];

  const HERO_LABELS = {
    MEHALO: "Halo Tank · Heavy Armor",
    MEAUREL: "Aurelie · Hero Commando",
    MESTRK: "Storm Crown · Strike Facility",
    HaloStorm: "Halo Storm · Superweapon",
    KIANVIL: "Anvil · Twin-Barrel Tank",
    KIFOREM: "The Foreman · Hero Commando",
    KISTRK: "Rocket Furnace · Strike Facility",
    FurnaceRocket: "Furnace Rocket · Superweapon",
    VCBEHEM: "Behemoth · Heavy Walker",
    VCCANTOR: "The Cantor · Psionic Hero",
    VCSTRK: "Choir Loft · Strike Facility",
    GrandChorus: "Grand Chorus · Superweapon",
  };

  // Complete 33-entry tech progression per side (every unit & structure included).
  const TECH_TIERS = {
    ME: [
      { tier: "Tier 0", title: "Base Core & Early Troops", ids: ["MEYARD", "MEPOWR", "MEREFN", "MEBARR", "MEWARD", "MEARC", "MEWRIGHT", "MEWALL"] },
      { tier: "Tier 1", title: "Production, Naval & Defense", ids: ["MEFACT", "MEDOCK", "MEGUNN", "MEFLAK", "MEGLEAN", "MESKIFF", "MEVIGIL", "MEBARGE", "MEKEEL", "MEDEPO"] },
      { tier: "Tier 2", title: "Radar, Air & Siege", ids: ["MERADR", "MEPADS", "MEHEVY", "MEAEGIS", "MELENS", "MEKITE", "MESWIFT", "MEFOUND"] },
      { tier: "Tier 3", title: "High Tech & Superweapons", ids: ["MELABO", "MEMINT", "MEHALO", "MEAUREL", "MESPIRE", "MESTRK", "MESUPP"] },
    ],
    KI: [
      { tier: "Tier 0", title: "Base Core & Early Troops", ids: ["KIYARD", "KIPOWR", "KIREFN", "KIBARR", "KISTOKE", "KIBOIL", "KIFITTER", "KIWALL"] },
      { tier: "Tier 1", title: "Production, Naval & Defense", ids: ["KIFACT", "KIDOCK", "KIGUNN", "KIFLAK", "KIHAUL", "KIRIVET", "KIRATTLE", "KICRATE", "KITUG", "KIDEPO"] },
      { tier: "Tier 2", title: "Radar, Air & Siege", ids: ["KIRADR", "KIPADS", "KIHEVY", "KIBURN", "KITHUMP", "KIGYRO", "KIBOMB", "KIWORKS"] },
      { tier: "Tier 3", title: "High Tech & Superweapons", ids: ["KILABO", "KIMINT", "KIANVIL", "KIFOREM", "KIDREAD", "KISTRK", "KISUPP"] },
    ],
    VC: [
      { tier: "Tier 0", title: "Base Core & Early Troops", ids: ["VCYARD", "VCPOWR", "VCREFN", "VCBARR", "VCACOLY", "VCSPIT", "VCGRAFT", "VCHOUND", "VCWALL"] },
      { tier: "Tier 1", title: "Production, Naval & Defense", ids: ["VCFACT", "VCDOCK", "VCGUNN", "VCFLAK", "VCGRAZE", "VCBEETLE", "VCTHORN", "VCLOUSE", "VCEEL", "VCDEPO"] },
      { tier: "Tier 2", title: "Radar, Air & Siege", ids: ["VCRADR", "VCPADS", "VCHEVY", "VCSNAIL", "VCWASP", "VCMOTH", "VCMOTHER"] },
      { tier: "Tier 3", title: "High Tech & Superweapons", ids: ["VCLABO", "VCMINT", "VCBEHEM", "VCCANTOR", "VCKRAKEN", "VCSTRK", "VCSUPP"] },
    ],
  };

  const state = {
    catalog: null,
    activeDossier: "ME",
    side: "ALL",
    cat: "ALL",
    target: "ALL",
    query: "",
    sort: "default",
    matrixMode: "units",
    mobilePair: "ME-KI",
    mobileLimit: 12,
    userExpandedAll: false,
    activeUnitId: null,
  };

  let cachedEntries = null;
  const allEntries = () => {
    if (cachedEntries) return cachedEntries;
    const c = state.catalog;
    const units = c.units.map((u) => ({ ...u, entryKind: "unit" }));
    const buildings = c.buildings.map((b) => ({ ...b, entryKind: "building" }));
    const neutrals = c.neutralStructures.map((n) => ({
      id: n.id,
      name: n.name,
      side: "NE",
      category: "neutral",
      roleKey: "neutral",
      roleLabel: "Capturable Tech Structure",
      cost: 0,
      hp: n.hp,
      armor: n.armor,
      speed: 0,
      power: 0,
      sight: 6,
      hitsGround: false,
      hitsAir: false,
      maxDps: 0,
      groundDps: 0,
      airDps: 0,
      maxRange: 0,
      groundRange: 0,
      airRange: 0,
      prerequisites: [],
      traits: ["Engineer Capture", "Unsellable"],
      description: n.effect,
      image: n.image,
      entryKind: "neutral",
    }));
    cachedEntries = [...units, ...buildings, ...neutrals];
    return cachedEntries;
  };

  const findEntry = (id) => allEntries().find((e) => e.id.toLowerCase() === String(id).toLowerCase());

  const mobileMql = window.matchMedia("(max-width: 760px)");
  const isMobileViewport = () => mobileMql.matches;

  // Target-aware nominal base DPS & range so "Hits Ground" never advertises
  // an air-only secondary's DPS or range (and vice versa for "Hits Air").
  const activeDps = (e) => {
    if (state.target === "ground") return e.groundDps ?? e.maxDps ?? 0;
    if (state.target === "air") return e.airDps ?? e.maxDps ?? 0;
    return e.maxDps ?? 0;
  };

  const activeRange = (e) => {
    if (state.target === "ground") return e.groundRange ?? e.maxRange ?? 0;
    if (state.target === "air") return e.airRange ?? e.maxRange ?? 0;
    return e.maxRange ?? 0;
  };

  const hasExplicitFilterState = () =>
    state.side !== "ALL" ||
    state.cat !== "ALL" ||
    state.target !== "ALL" ||
    state.query.trim().length > 0 ||
    state.sort !== "default";

  // Keep shareable URLs deterministic: filtered arsenal URLs always anchor to
  // `#arsenal` (never retaining a stale `#kiln`/`#meridian`/`#choir` hash that
  // would contradict `?side=VC&cat=vehicle`).
  const syncUrl = ({ hashOverride } = {}) => {
    const p = new URLSearchParams();
    if (state.side !== "ALL") p.set("side", state.side);
    if (state.cat !== "ALL") p.set("cat", state.cat);
    if (state.target !== "ALL") p.set("target", state.target);
    if (state.query.trim()) p.set("q", state.query.trim());
    if (state.sort !== "default") p.set("sort", state.sort);
    if (state.activeUnitId) p.set("unit", state.activeUnitId);
    const qs = p.toString();

    let nextHash = location.hash;
    if (hashOverride !== undefined) {
      nextHash = hashOverride;
    } else if (hasExplicitFilterState() && ["#meridian", "#kiln", "#choir"].includes(nextHash.toLowerCase())) {
      nextHash = "#arsenal";
    }
    history.replaceState(null, "", `${location.pathname}${qs ? `?${qs}` : ""}${nextHash}`);
  };

  const scrollRosterIntoViewIfBelow = () => {
    // On mobile, preserve the focused search input position inside the drawer
    // instead of yanking it off-screen; users tap "Show N entries" when ready.
    if (isMobileViewport()) return;
    const grid = document.getElementById("roster-grid");
    const bar = document.getElementById("roster-filter-bar");
    if (!grid) return;
    // Use fixed sticky-header + filter-bar height (never bar.getBoundingClientRect().bottom,
    // which goes negative if the parent section scrolled above the viewport).
    const stickyOffset = 64 + (bar ? bar.offsetHeight : 0) + 16;
    const gridTop = grid.getBoundingClientRect().top;
    if (gridTop < stickyOffset - 12) {
      const targetY = window.scrollY + gridTop - stickyOffset;
      window.scrollTo({ top: Math.max(0, targetY), behavior: "instant" });
    }
  };

  // ── Smart Search (Multi-Word, Hyphen/Plural Normalized, Tactical Synonyms) ─
  const entrySearchBlob = (e) => {
    if (e._blob) return e._blob;
    const extras = [];
    if (e.hitsAir) extras.push("aa anti air antiair air defense aircraft flak");
    if (e.hitsGround) extras.push("ground land surface");
    if (e.category === "naval" || e.roleKey === "dock") extras.push("ship boat navy sea water fleet");
    if (e.category === "aircraft" || e.roleKey === "pad") extras.push("air plane flyer aircraft");
    if (e.roleKey === "light_armor" || e.roleKey === "heavy_armor") extras.push("tank armor vehicle");
    if (e.roleKey === "artillery" || e.roleKey === "capital_ship") extras.push("artillery siege mortar long range");
    if (e.roleKey === "harvester" || e.roleKey === "refinery" || e.roleKey === "mint" || e.id === "CVPUMP") {
      extras.push("miner ore harvester economy money income credit");
    }
    if (e.roleKey === "hero") extras.push("hero commando elite");
    if (e.roleKey === "mcv" || e.roleKey === "yard") extras.push("mcv base construction yard");
    if ((e.traits || []).some((t) => /heal|repair/i.test(t)) || e.id === "CVINFI" || e.id === "CVWORX") {
      extras.push("heal regen regeneration repair");
    }
    if (e.category === "superweapon_building") extras.push("superweapon strike nuke rocket storm");

    e._blob = normalize(
      [
        e.name,
        e.id,
        e.roleLabel,
        SIDE_NAMES[e.side],
        e.category,
        e.description,
        e.locomotion,
        e.armor,
        ...(e.traits || []),
        ...(e.prerequisites || []),
        ...(e.quotes || []),
        e.primary?.name,
        e.primary?.warhead,
        ...(e.primary?.flags || []),
        ...(e.primary?.strongVs || []),
        e.secondary?.name,
        e.secondary?.warhead,
        ...(e.secondary?.flags || []),
        ...(e.secondary?.strongVs || []),
        e.weapon?.name,
        e.weapon?.warhead,
        ...(e.weapon?.flags || []),
        ...(e.weapon?.strongVs || []),
        e.superweapon,
        ...extras,
      ]
        .filter(Boolean)
        .join(" "),
    );
    return e._blob;
  };

  const matchesQuery = (e, rawQuery) => {
    let q = normalize(rawQuery);
    if (!q) return true;
    q = q
      .replace(/\banti air\b/g, "antiair")
      .replace(/\bair defense\b/g, "antiair")
      .replace(/\bmind control\b/g, "mindcontrol");
    const tokens = q.split(" ").filter(Boolean).map(stem);
    const blob = entrySearchBlob(e).replace(/\bmind control\b/g, "mindcontrol");
    return tokens.every((tok) => {
      if (tok === "aa" || tok === "antiair") return e.hitsAir === true || blob.includes("antiair");
      return blob.includes(tok);
    });
  };

  const filterEntries = (overrides = {}) => {
    const side = overrides.side ?? state.side;
    const cat = overrides.cat ?? state.cat;
    const target = overrides.target ?? state.target;
    const query = overrides.query ?? state.query;

    return allEntries().filter((e) => {
      if (side !== "ALL" && e.side !== side) return false;
      if (cat !== "ALL") {
        if (cat === "defense") {
          if (e.category !== "defense" && e.category !== "wall") return false;
        } else if (e.category !== cat) {
          return false;
        }
      }
      if (target === "ground" && !e.hitsGround) return false;
      if (target === "air" && !e.hitsAir) return false;
      return matchesQuery(e, query);
    });
  };

  // ── Dossier + Complete 33-Entry Tech Tree Renderer ─────────────────────────
  const renderTechTree = (sideId) => {
    const tiers = TECH_TIERS[sideId] ?? TECH_TIERS.ME;
    document.querySelectorAll("#tree-side-pills .filter-pill").forEach((btn) => {
      const active = btn.dataset.side === sideId;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-pressed", String(active));
    });

    const container = document.getElementById("tech-tree-grid");
    if (!container) return;
    container.innerHTML = tiers
      .map((col) => {
        const nodes = col.ids
          .map((id) => {
            const e = findEntry(id);
            if (!e) return "";
            const meta = e.cost > 0 ? `$${e.cost} · ${e.roleLabel}` : e.roleLabel;
            const reqText =
              e.prerequisites && e.prerequisites.length > 0
                ? `Req: ${e.prerequisites.join(" + ")}`
                : "Starting / Core";
            return `
              <button type="button" class="tech-node" data-inspect="${esc(e.id)}">
                <img src="../assets/${esc(e.image)}" alt="${esc(e.name)}" width="88" height="70" loading="lazy">
                <div>
                  <strong>${esc(e.name)}</strong>
                  <small>${esc(meta)}</small>
                  <span class="tech-prereq">${esc(reqText)}</span>
                </div>
              </button>`;
          })
          .join("");
        return `
          <div class="tech-tier">
            <div class="tech-tier-head">
              <span>${esc(col.tier)} · ${col.ids.length} entries</span>
              <h3>${esc(col.title)}</h3>
            </div>
            <div class="tech-nodes">${nodes}</div>
          </div>`;
      })
      .join("");

    container.querySelectorAll("[data-inspect]").forEach((btn) => {
      btn.addEventListener("click", () => openInspector(btn.dataset.inspect));
    });
  };

  const renderDossier = (sideId, { updateHash = false } = {}) => {
    state.activeDossier = sideId;
    const side = state.catalog.sides.find((s) => s.id === sideId) ?? state.catalog.sides[0];
    document.querySelectorAll("#dossier-tabs .dossier-tab").forEach((btn) => {
      const active = btn.dataset.side === side.id;
      btn.classList.toggle("active", active);
      btn.setAttribute("aria-selected", String(active));
      btn.tabIndex = active ? 0 : -1;
    });

    if (updateHash && SIDE_SLUGS[side.id]) {
      // Canonical dossier-only URL without conflicting Arsenal filter params.
      history.replaceState(null, "", `${location.pathname}#${SIDE_SLUGS[side.id]}`);
    }

    const hero = findEntry(side.heroId);
    const flagship = findEntry(FLAGSHIP_BY_SIDE[side.id]);
    const strike = state.catalog.superweapons.find((s) => s.id === side.strikeSuperweapon);
    const support = state.catalog.superweapons.find((s) => s.id === side.supportSuperweapon);

    const galleryHtml = side.heroArt
      .map((path) => {
        const id = path.split("/").pop().replace(".png", "");
        const caption = HERO_LABELS[id] || id;
        return `<figure class="dossier-shot"><img src="../assets/${esc(path)}" alt="${esc(caption)}" width="600" height="480"><figcaption>${esc(caption)}</figcaption></figure>`;
      })
      .join("");

    const countriesHtml = side.countries
      .map(
        (c) => `
        <div class="country-card">
          <h4>${esc(c.name)} <span class="chip ${SIDE_CHIP[side.id]}">${esc(c.shortBonus || c.color)}</span></h4>
          <p>${esc(c.bonus)}</p>
        </div>`,
      )
      .join("");

    const voiceButtons = [
      flagship?.voiceAudio
        ? `<button type="button" class="audio-btn" data-dossier-voice="../assets/${esc(flagship.voiceAudio)}" aria-pressed="false">▶ ${esc(flagship.name)} Voice</button>`
        : "",
      hero?.voiceAudio
        ? `<button type="button" class="audio-btn" data-dossier-voice="../assets/${esc(hero.voiceAudio)}" aria-pressed="false">▶ ${esc(hero.name)} Voice</button>`
        : "",
    ]
      .filter(Boolean)
      .join("");

    const countryNames = side.countries.map((c) => c.name);
    const countryList =
      countryNames.length > 1
        ? `${countryNames.slice(0, -1).join(", ")}, or ${countryNames[countryNames.length - 1]}`
        : countryNames[0] || side.name;

    const panel = document.getElementById("dossier-panel");
    panel.style.borderTop = `3px solid ${side.accent}`;
    panel.setAttribute("aria-labelledby", `tab-${side.id}`);
    panel.innerHTML = `
      <div>
        <span class="chip ${SIDE_CHIP[side.id]}">${esc(side.mobility)}</span>
        <h3 style="margin: 10px 0 4px; font-size: 28px; letter-spacing: -0.02em;">${esc(side.name)}</h3>
        <p style="margin: 0 0 12px; font-family: var(--font-mono); font-size: 13px; color: var(--ink-muted);">${esc(side.tagline)}</p>
        <p style="margin: 0 0 16px; color: var(--ink-secondary);">${esc(side.summary)}</p>
        <dl class="faction-specs">
          <div class="faction-spec-row"><dt>Signature Edge</dt><dd>${esc(side.strength)}</dd></div>
          <div class="faction-spec-row"><dt>Hero Commando</dt><dd>${esc(hero?.name ?? "")}</dd></div>
          <div class="faction-spec-row"><dt>Strike Power</dt><dd>${esc(strike?.name ?? "")} (${esc(strike?.rechargeMinutes ?? "")} min)</dd></div>
          <div class="faction-spec-row"><dt>Support Power</dt><dd>${esc(support?.name ?? "")} (${esc(support?.rechargeMinutes ?? "")} min)</dd></div>
        </dl>
        <h4 style="margin: 18px 0 4px; font-family: var(--font-mono); font-size: 12px; letter-spacing: .12em; text-transform: uppercase; color: var(--amber);">
          Playable Countries (${side.countries.length})
        </h4>
        <div class="countries-grid">${countriesHtml}</div>
        <div style="margin-top: 18px; display: flex; flex-wrap: wrap; gap: 10px; align-items: center;">
          <button type="button" class="btn btn-secondary btn-sm" data-filter-this-side="${esc(side.id)}">Filter Arsenal to ${esc(side.name)} ↓</button>
          <a class="btn btn-primary btn-sm" href="../play/">Open Game →</a>
          ${voiceButtons}
        </div>
        <p class="dossier-play-hint">
          In Skirmish setup, select <strong>${esc(countryList)}</strong> under <strong>Country</strong> to play as ${esc(side.name)}.
        </p>
      </div>
      <div class="dossier-gallery">${galleryHtml}</div>
    `;

    panel.querySelector("[data-filter-this-side]")?.addEventListener("click", () => {
      state.side = side.id;
      state.cat = "ALL";
      state.target = "ALL";
      state.query = "";
      state.mobileLimit = 12;
      state.userExpandedAll = false;
      const searchInput = document.getElementById("roster-search");
      if (searchInput) searchInput.value = "";
      syncUrl({ hashOverride: "#arsenal" });
      renderRoster();
      document.getElementById("arsenal")?.scrollIntoView({ behavior: "instant", block: "start" });
    });

    panel.querySelectorAll("[data-dossier-voice]").forEach((btn) => {
      btn.addEventListener("click", () => {
        window.glasnostAudio?.toggle(btn.dataset.dossierVoice, btn, "■ Stop");
      });
    });

    renderTechTree(side.id);
  };

  // ── Arsenal Roster Renderer ────────────────────────────────────────────────
  const syncFilterPills = () => {
    document.querySelectorAll("#side-filters .filter-pill").forEach((b) => {
      const val = b.dataset.side;
      const active = val === state.side;
      const count = filterEntries({ side: val }).length;
      b.textContent = `${SIDE_SHORT[val]} (${count})`;
      b.classList.toggle("active", active);
      b.setAttribute("aria-pressed", String(active));
      b.disabled = !active && count === 0;
    });

    document.querySelectorAll("#cat-filters .filter-pill").forEach((b) => {
      const val = b.dataset.cat;
      const active = val === state.cat;
      const count = filterEntries({ cat: val }).length;
      b.textContent = `${CAT_LABELS[val]} (${count})`;
      b.classList.toggle("active", active);
      b.setAttribute("aria-pressed", String(active));
      b.disabled = !active && count === 0;
    });

    document.querySelectorAll("#target-filters .filter-pill").forEach((b) => {
      const val = b.dataset.target;
      const active = val === state.target;
      const count = filterEntries({ target: val }).length;
      b.textContent = `${TARGET_LABELS[val]} (${count})`;
      b.classList.toggle("active", active);
      b.setAttribute("aria-pressed", String(active));
      b.disabled = !active && count === 0;
    });
  };

  const targetChipHtml = (e) => {
    if (e.hitsAir && e.hitsGround) return `<span class="chip chip-aa">Hits: Ground &amp; Air</span>`;
    if (e.hitsAir) return `<span class="chip chip-aa">Anti-Air Only</span>`;
    if (e.hitsGround) return `<span class="chip">Hits: Ground</span>`;
    return "";
  };

  const weaponLineHtml = (w, secondary = false) => {
    if (!w) return "";
    const dmg = `${w.damage}${w.burst > 1 ? `×${w.burst}` : ""}`;
    const targetTag = w.aa && !w.ag ? "Air Only" : w.aa ? "Ground & Air" : "Ground";
    const strong = w.strongVs?.length ? ` · Strong vs ${w.strongVs.slice(0, 2).join("/")}` : "";
    return `<div class="roster-weapon${secondary ? " secondary" : ""}"><strong>${esc(w.name)}</strong> · ${w.dps.toFixed(0)} DPS (${dmg} / ${w.rofSeconds.toFixed(1)}s) · Rng ${esc(w.range)} · ${esc(targetTag)}${esc(strong)}</div>`;
  };

  const renderRoster = ({ scrollOnChange = false } = {}) => {
    let list = filterEntries();
    syncFilterPills();

    if (state.sort === "dps-desc") list.sort((a, b) => activeDps(b) - activeDps(a) || a.name.localeCompare(b.name));
    else if (state.sort === "range-desc") list.sort((a, b) => activeRange(b) - activeRange(a) || a.name.localeCompare(b.name));
    else if (state.sort === "cost-asc") list.sort((a, b) => a.cost - b.cost || a.name.localeCompare(b.name));
    else if (state.sort === "cost-desc") list.sort((a, b) => b.cost - a.cost || a.name.localeCompare(b.name));
    else if (state.sort === "hp-desc") list.sort((a, b) => b.hp - a.hp || a.name.localeCompare(b.name));
    else if (state.sort === "speed-desc") list.sort((a, b) => (b.speed || 0) - (a.speed || 0) || a.name.localeCompare(b.name));
    else if (state.sort === "name-asc") list.sort((a, b) => a.name.localeCompare(b.name));

    const total = allEntries().length;
    const mobile = isMobileViewport();
    const limit = state.userExpandedAll ? list.length : state.mobileLimit;
    const visibleList = mobile && list.length > limit ? list.slice(0, limit) : list;

    const statusText =
      visibleList.length < list.length
        ? `Showing ${visibleList.length} of ${list.length} matching (${total} total)`
        : `Showing ${list.length} of ${total} entries`;
    document.getElementById("roster-count").textContent = statusText;

    const badge = document.getElementById("roster-filter-badge");
    if (badge) {
      badge.textContent =
        visibleList.length < list.length
          ? `${visibleList.length}/${list.length} shown ▾`
          : `${list.length} ${list.length === 1 ? "match" : "matches"} ▾`;
    }
    const mStatus = document.getElementById("roster-mobile-status");
    if (mStatus) mStatus.textContent = `${list.length} of ${total} matching`;
    const mApply = document.getElementById("roster-mobile-apply");
    if (mApply) mApply.textContent = `Show ${list.length} ${list.length === 1 ? "entry" : "entries"} ↓`;

    const grid = document.getElementById("roster-grid");
    const moreBox = document.getElementById("roster-more");

    if (list.length === 0) {
      grid.innerHTML = `<div class="callout" style="grid-column: 1 / -1;"><strong>No matching units or structures.</strong><p>Try clearing your search query or clicking Reset.</p></div>`;
      if (moreBox) moreBox.hidden = true;
      if (scrollOnChange) scrollRosterIntoViewIfBelow();
      return;
    }

    grid.innerHTML = visibleList
      .map((e) => {
        const stats = [];
        if (e.cost > 0) stats.push(`<span class="stat-pill cost"><strong>$${e.cost}</strong></span>`);
        stats.push(`<span class="stat-pill">HP <strong>${e.hp}</strong></span>`);

        const dpsVal = activeDps(e);
        if (dpsVal > 0) {
          const dpsLabel = state.target === "ground" ? "Gnd DPS" : state.target === "air" ? "AA DPS" : "DPS";
          if (state.target === "ALL" && e.groundDps > 0 && e.airDps > 0 && Math.round(e.groundDps) !== Math.round(e.airDps)) {
            stats.push(`<span class="stat-pill">DPS <strong>${Math.round(e.groundDps)}G/${Math.round(e.airDps)}A</strong></span>`);
          } else {
            stats.push(`<span class="stat-pill">${dpsLabel} <strong>${Math.round(dpsVal)}</strong></span>`);
          }
        }
        if (e.entryKind === "unit") {
          stats.push(`<span class="stat-pill">Spd <strong>${e.speed}</strong></span>`);
        } else if (e.entryKind === "building" && e.power !== 0) {
          const sign = e.power > 0 ? `+${e.power}` : `${e.power}`;
          stats.push(`<span class="stat-pill">Pwr <strong>${sign}</strong></span>`);
        }

        const primary = e.primary || e.weapon;
        const weaponsHtml = weaponLineHtml(primary, false) + weaponLineHtml(e.secondary, true);

        const targetChip = targetChipHtml(e);
        const traitChips = (e.traits || [])
          .filter((t) => t !== "Anti-Air Only")
          .slice(0, 3)
          .map((t) => `<span class="chip">${esc(t)}</span>`)
          .join("");

        return `
          <button type="button" class="roster-card" data-side="${esc(e.side)}" data-inspect="${esc(e.id)}">
            <div class="roster-top">
              <div class="roster-art">
                <img src="../assets/${esc(e.image)}" alt="${esc(e.name)}" width="240" height="192" loading="lazy">
              </div>
              <div class="roster-meta">
                <h3>${esc(e.name)}</h3>
                <span class="roster-role">${esc(SIDE_NAMES[e.side])} · ${esc(e.roleLabel)}</span>
                <div class="stat-strip">${stats.join("")}</div>
              </div>
            </div>
            <div class="roster-foot">
              <p class="roster-blurb">${esc(e.description)}</p>
              ${weaponsHtml}
              <div class="roster-traits">${targetChip}${traitChips}</div>
            </div>
          </button>`;
      })
      .join("");

    grid.querySelectorAll("[data-inspect]").forEach((btn) => {
      btn.addEventListener("click", () => openInspector(btn.dataset.inspect));
    });

    if (moreBox) {
      const remaining = list.length - visibleList.length;
      if (remaining > 0) {
        moreBox.hidden = false;
        moreBox.innerHTML = `
          <div style="display: flex; flex-wrap: wrap; justify-content: center; gap: 10px;">
            <button type="button" class="btn btn-secondary" id="roster-show-more">Show ${Math.min(12, remaining)} more (${remaining} left)</button>
            <button type="button" class="btn btn-ghost" id="roster-show-all">Show all ${list.length}</button>
          </div>`;
        document.getElementById("roster-show-more")?.addEventListener("click", () => {
          state.mobileLimit += 12;
          renderRoster();
        });
        document.getElementById("roster-show-all")?.addEventListener("click", () => {
          state.userExpandedAll = true;
          renderRoster();
        });
      } else {
        moreBox.hidden = true;
        moreBox.innerHTML = "";
      }
    }

    if (scrollOnChange) scrollRosterIntoViewIfBelow();
  };

  // ── Warhead & Armor Counter Matrix ─────────────────────────────────────────
  const pctClass = (v) => (v >= 85 ? "pct-high" : v >= 45 ? "pct-mid" : "pct-low");

  const renderWarheadGuide = () => {
    const tbody = document.getElementById("warhead-body");
    if (!tbody || !state.catalog.warheadGuide) return;
    tbody.innerHTML = state.catalog.warheadGuide
      .map((row) => {
        const na = row.airOnly;
        return `
        <tr>
          <td class="counter-family"><strong>${esc(row.family)}</strong></td>
          <td class="counter-users">${esc(row.users)}</td>
          <td data-label="vs Infantry" class="${na ? "pct-na" : pctClass(row.infantry)}">${esc(row.infantryLabel || `${row.infantry}%`)}</td>
          <td data-label="vs Light Armor" class="${pctClass(row.light)}">${esc(row.lightLabel || `${row.light}%`)}</td>
          <td data-label="vs Heavy Armor" class="${na ? "pct-na" : pctClass(row.heavy)}">${esc(row.heavyLabel || `${row.heavy}%`)}</td>
          <td data-label="vs Buildings" class="${na ? "pct-na" : pctClass(row.building)}">${esc(row.buildingLabel || `${row.building}%`)}</td>
        </tr>`;
      })
      .join("");
  };

  // ── Side-by-Side Comparison Matrix ─────────────────────────────────────────
  const applyMobilePairVisibility = () => {
    const pair = state.mobilePair.split("-");
    document.querySelectorAll("#mobile-pair-bar .filter-pill").forEach((b) => {
      const active = b.dataset.pair === state.mobilePair;
      b.classList.toggle("active", active);
      b.setAttribute("aria-pressed", String(active));
    });
    document.querySelectorAll("#matrix-table [data-col-side]").forEach((cell) => {
      cell.classList.toggle("hide-mobile", !pair.includes(cell.dataset.colSide));
    });
  };

  const renderMatrix = (mode) => {
    state.matrixMode = mode;
    document.querySelectorAll("#matrix-tabs .filter-pill").forEach((b) => {
      const active = b.dataset.matrix === mode;
      b.classList.toggle("active", active);
      b.setAttribute("aria-pressed", String(active));
    });
    const rows = mode === "units" ? UNIT_ROLE_ORDER : BLD_ROLE_ORDER;
    const pool = mode === "units" ? state.catalog.units : state.catalog.buildings;
    const tbody = document.getElementById("matrix-body");

    tbody.innerHTML = rows
      .map(([roleKey, roleName]) => {
        const cells = ["ME", "KI", "VC"]
          .map((side) => {
            const item = pool.find((x) => x.side === side && x.roleKey === roleKey);
            if (!item) return `<td data-col-side="${side}"><span style="color: var(--ink-muted)">—</span></td>`;
            const dpsPart =
              item.groundDps > 0 && item.airDps > 0 && Math.round(item.groundDps) !== Math.round(item.airDps)
                ? `${Math.round(item.groundDps)}G/${Math.round(item.airDps)}A DPS`
                : item.maxDps > 0
                  ? `${Math.round(item.maxDps)} DPS`
                  : `Spd ${item.speed}`;
            const sub =
              mode === "units"
                ? `$${item.cost} · ${item.hp} HP · ${dpsPart}`
                : `$${item.cost} · ${item.hp} HP${item.power ? ` · Pwr ${item.power > 0 ? "+" : ""}${item.power}` : ""}`;
            return `
              <td data-col-side="${side}">
                <button type="button" class="matrix-entry" data-inspect="${esc(item.id)}">
                  <img src="../assets/${esc(item.image)}" alt="${esc(item.name)}" width="120" height="96" loading="lazy">
                  <div>
                    <strong>${esc(item.name)}</strong>
                    <span>${esc(sub)}</span>
                  </div>
                </button>
              </td>`;
          })
          .join("");
        return `<tr><th scope="row" class="matrix-role-cell">${esc(roleName)}</th>${cells}</tr>`;
      })
      .join("");

    tbody.querySelectorAll("[data-inspect]").forEach((btn) => {
      btn.addEventListener("click", () => openInspector(btn.dataset.inspect));
    });

    applyMobilePairVisibility();
  };

  // ── Superweapons Renderer ──────────────────────────────────────────────────
  const renderSuperweapons = () => {
    const grid = document.getElementById("superweapons-grid");
    grid.innerHTML = state.catalog.superweapons
      .map(
        (sw) => `
        <article class="faction-card" data-side="${esc(sw.side)}">
          <div class="roster-top" style="grid-template-columns: 120px minmax(0, 1fr);">
            <div class="roster-art" style="width: 120px;">
              <img src="../assets/${esc(sw.image)}" alt="${esc(sw.name)}" width="240" height="192" loading="lazy">
            </div>
            <div class="roster-meta">
              <span class="chip ${SIDE_CHIP[sw.side]}" style="margin-bottom: 6px;">${esc(SIDE_NAMES[sw.side])} · ${esc(sw.kind)}</span>
              <h3>${esc(sw.name)}</h3>
              <span class="roster-role">From ${esc(sw.buildingName)}</span>
            </div>
          </div>
          <div class="roster-foot">
            <div class="stat-strip" style="margin-bottom: 4px;">
              <span class="stat-pill cost">Recharge <strong>${esc(sw.rechargeMinutes)} min</strong></span>
              <span class="stat-pill">Radius <strong>${esc(sw.radius)} cells</strong></span>
              <span class="stat-pill">${sw.radarAimable ? "Radar &amp; Map Aim" : "Battlefield Aim"}</span>
            </div>
            <p class="roster-blurb">${esc(sw.description)}</p>
          </div>
        </article>`,
      )
      .join("");
  };

  // ── Detail Inspector Modal ─────────────────────────────────────────────────
  const dialog = document.getElementById("unit-dialog");

  const renderVersesBars = (w) => {
    const v = w?.verses;
    if (!v) return "";
    // Air-only launchers cannot target infantry, heavy tanks, or buildings;
    // display only their valid airborne matchup (all Free Pack aircraft use Light armor).
    if (w.aa && !w.ag) {
      const pct = v.light;
      const fill = pct >= 85 ? "high" : pct >= 45 ? "mid" : "low";
      return `
        <div class="verses-bars" style="grid-template-columns: 1fr;" aria-label="Air-only warhead multiplier">
          <div class="verse-row" style="grid-template-columns: 148px minmax(0, 1fr) 44px;">
            <span>Aircraft (Light)</span>
            <div class="verse-track"><div class="verse-fill ${fill}" style="width: ${Math.min(100, pct)}%"></div></div>
            <span class="${pctClass(pct)}">${pct}%</span>
          </div>
        </div>
        <p style="margin: 6px 0 0; font-size: 12px; color: var(--ink-muted);">Air-only weapon: cannot fire on ground infantry, vehicles, or buildings (all Free Pack aircraft use Light armor).</p>`;
    }

    const rows = [
      ["Infantry", v.infantry],
      ["Light Armor", v.light],
      ["Heavy Armor", v.heavy],
      ["Buildings", v.building],
    ];
    return `
      <div class="verses-bars" aria-label="Warhead damage multipliers by armor class">
        ${rows
          .map(([label, pct]) => {
            const fill = pct >= 85 ? "high" : pct >= 45 ? "mid" : "low";
            return `
              <div class="verse-row">
                <span>${esc(label)}</span>
                <div class="verse-track"><div class="verse-fill ${fill}" style="width: ${Math.min(100, pct)}%"></div></div>
                <span class="${pctClass(pct)}">${pct}%</span>
              </div>`;
          })
          .join("")}
      </div>`;
  };

  const renderWeaponCard = (label, w) => {
    if (!w) return "";
    const flags = (w.flags || []).map((f) => `<span class="chip${/air/i.test(f) ? " chip-aa" : ""}">${esc(f)}</span>`).join("");
    const counterChips = [
      ...(w.strongVs || []).map((t) => `<span class="chip chip-choir">Strong vs ${esc(t)}</span>`),
      ...(w.weakVs || []).map((t) => `<span class="chip chip-kiln">Weak vs ${esc(t)}</span>`),
    ].join("");
    const dmgText = `${w.damage}${w.burst > 1 ? ` × ${w.burst}` : ""}`;
    return `
      <div class="weapon-box">
        <h4>
          <span>${esc(label)}: ${esc(w.name)}</span>
          <span>${w.dps.toFixed(1)} nominal DPS · ${dmgText} every ${w.rofSeconds.toFixed(2)}s · Range ${esc(w.range)}${w.minRange ? ` (min ${esc(w.minRange)})` : ""}</span>
        </h4>
        <div class="roster-traits">${flags}${counterChips}</div>
        ${renderVersesBars(w)}
      </div>`;
  };

  const openInspector = (id) => {
    const e = findEntry(id);
    if (!e || !dialog) return;

    state.activeUnitId = e.id;
    syncUrl();

    const sideAccent = {
      ME: "var(--meridian)",
      KI: "var(--kiln)",
      VC: "var(--choir)",
      NE: "var(--amber)",
    }[e.side];
    dialog.style.borderTopColor = sideAccent;

    document.getElementById("dialog-kicker").textContent = `${SIDE_NAMES[e.side]} · ${e.roleLabel} · ${e.id}`;
    document.getElementById("dialog-title").textContent = e.name;

    const stats = [];
    if (e.cost > 0) stats.push(["Cost", `$${e.cost}`]);
    stats.push(["Strength", `${e.hp} HP`]);
    stats.push(["Armor Class", e.armor || "none"]);
    if (e.groundDps > 0 && e.airDps > 0 && Math.abs(e.groundDps - e.airDps) > 0.1) {
      stats.push(["Ground DPS", `${e.groundDps.toFixed(1)} /s`]);
      stats.push(["Anti-Air DPS", `${e.airDps.toFixed(1)} /s`]);
    } else if (e.groundDps > 0) {
      stats.push(["Ground DPS", `${e.groundDps.toFixed(1)} /s`]);
    } else if (e.airDps > 0) {
      stats.push(["Anti-Air DPS", `${e.airDps.toFixed(1)} /s`]);
    }
    if (e.cost > 0 && e.hp > 0) stats.push(["HP per $100", (e.hp / (e.cost / 100)).toFixed(0)]);
    if (e.cost > 0 && e.groundDps > 0) {
      stats.push(["Gnd DPS/$100", (e.groundDps / (e.cost / 100)).toFixed(1)]);
    } else if (e.cost > 0 && e.airDps > 0) {
      stats.push(["AA DPS/$100", (e.airDps / (e.cost / 100)).toFixed(1)]);
    }
    if (e.entryKind === "unit") {
      stats.push(["Speed", String(e.speed)]);
      stats.push(["Locomotion", e.locomotion]);
    } else if (e.entryKind === "building") {
      stats.push(["Power", e.power > 0 ? `+${e.power}` : String(e.power)]);
    }
    stats.push(["Sight", `${e.sight} cells`]);

    const statsHtml = stats
      .map(([k, v]) => `<div class="dialog-stat"><span>${esc(k)}</span><strong>${esc(v)}</strong></div>`)
      .join("");

    const prereqHtml =
      e.prerequisites && e.prerequisites.length > 0
        ? `<p style="margin: 0; font-size: 13.5px; color: var(--ink-secondary);"><strong style="color: var(--ink-primary);">Requires:</strong> ${e.prerequisites.map(esc).join(" + ")}</p>`
        : "";

    const weaponsHtml =
      renderWeaponCard("Primary Weapon", e.primary || e.weapon) +
      renderWeaponCard("Secondary Weapon", e.secondary);

    const voiceButton = e.voiceAudio
      ? `<button type="button" class="audio-btn" id="dialog-voice-btn" data-voice-src="../assets/${esc(e.voiceAudio)}" aria-pressed="false">▶ Play Voice Clip</button>`
      : "";

    const quotesHtml =
      e.quotes && e.quotes.length === 3
        ? `
        <div>
          <div style="display: flex; align-items: center; justify-content: space-between; gap: 10px; margin-bottom: 8px; flex-wrap: wrap;">
            <span class="section-kicker">In-Game Voice Replies</span>
            ${voiceButton}
          </div>
          <div class="quote-list">
            <div class="quote-item"><small>Select</small>“${esc(e.quotes[0])}”</div>
            <div class="quote-item"><small>Move</small>“${esc(e.quotes[1])}”</div>
            <div class="quote-item"><small>Attack</small>“${esc(e.quotes[2])}”</div>
          </div>
        </div>`
        : "";

    const traitsHtml =
      e.traits && e.traits.length > 0
        ? `<div class="roster-traits">${targetChipHtml(e)}${e.traits
            .filter((t) => t !== "Anti-Air Only")
            .map((t) => `<span class="chip chip-amber">${esc(t)}</span>`)
            .join("")}</div>`
        : targetChipHtml(e)
          ? `<div class="roster-traits">${targetChipHtml(e)}</div>`
          : "";

    document.getElementById("dialog-body").innerHTML = `
      <div class="dialog-hero">
        <img src="../assets/${esc(e.image)}" alt="${esc(e.name)}" width="240" height="192">
        <div style="display: grid; gap: 10px;">
          <p style="margin: 0; color: var(--ink-secondary);">${esc(e.description)}</p>
          ${prereqHtml}
          ${e.superweapon ? `<p style="margin: 0; font-size: 13.5px; color: var(--amber-bright);"><strong>Grants Superweapon:</strong> ${esc(e.superweapon)}</p>` : ""}
          ${traitsHtml}
        </div>
      </div>
      <div class="dialog-stats">${statsHtml}</div>
      ${weaponsHtml}
      ${quotesHtml}
    `;

    const vBtn = document.getElementById("dialog-voice-btn");
    vBtn?.addEventListener("click", () => {
      window.glasnostAudio?.toggle(vBtn.dataset.voiceSrc, vBtn, "■ Stop Voice");
    });

    dialog.showModal();
  };

  const closeInspector = () => {
    window.glasnostAudio?.stop();
    if (!dialog) return;
    dialog.close();
    state.activeUnitId = null;
    syncUrl();
  };

  document.getElementById("dialog-close")?.addEventListener("click", closeInspector);
  dialog?.addEventListener("cancel", () => {
    window.glasnostAudio?.stop();
    state.activeUnitId = null;
    syncUrl();
  });
  dialog?.addEventListener("click", (ev) => {
    if (ev.target === dialog) closeInspector();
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

  document.getElementById("dialog-copy-link")?.addEventListener("click", (e) => copyCurrentUrl(e.currentTarget));
  document.getElementById("roster-copy-link")?.addEventListener("click", (e) => {
    syncUrl({ hashOverride: "#arsenal" });
    copyCurrentUrl(e.currentTarget);
  });

  // ── Wire Controls & Boot ───────────────────────────────────────────────────
  const bindEvents = () => {
    const tabsContainer = document.getElementById("dossier-tabs");
    document.querySelectorAll("#dossier-tabs .dossier-tab").forEach((btn) => {
      btn.addEventListener("click", () => renderDossier(btn.dataset.side, { updateHash: true }));
    });
    window.glasnostTablist?.(tabsContainer, ".dossier-tab", (tab) =>
      renderDossier(tab.dataset.side, { updateHash: true }),
    );

    document.querySelectorAll("#tree-side-pills .filter-pill").forEach((btn) => {
      btn.addEventListener("click", () => {
        const sideId = btn.dataset.side;
        renderDossier(sideId);
        const p = new URLSearchParams(location.search);
        p.set("side", sideId);
        history.replaceState(null, "", `${location.pathname}?${p.toString()}#tech-tree`);
      });
    });

    const filterToggle = document.getElementById("roster-filter-toggle");
    const filterBar = document.getElementById("roster-filter-bar");
    filterToggle?.addEventListener("click", () => {
      const open = filterBar.classList.toggle("open");
      filterToggle.setAttribute("aria-expanded", String(open));
    });
    document.getElementById("roster-mobile-apply")?.addEventListener("click", () => {
      filterBar?.classList.remove("open");
      filterToggle?.setAttribute("aria-expanded", "false");
      // Scroll to the filter toggle so reopening filters stays clearly visible
      // below the sticky header right above the first result card.
      filterToggle?.scrollIntoView({ behavior: "instant", block: "start" });
    });

    const onFilterChange = () => {
      state.mobileLimit = 12;
      state.userExpandedAll = false;
      syncUrl({ hashOverride: "#arsenal" });
      renderRoster({ scrollOnChange: true });
    };

    document.querySelectorAll("#side-filters .filter-pill").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.side = btn.dataset.side;
        onFilterChange();
      });
    });

    document.querySelectorAll("#cat-filters .filter-pill").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.cat = btn.dataset.cat;
        onFilterChange();
      });
    });

    document.querySelectorAll("#target-filters .filter-pill").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.target = btn.dataset.target;
        onFilterChange();
      });
    });

    document.getElementById("roster-search")?.addEventListener("input", (e) => {
      state.query = e.target.value;
      onFilterChange();
    });

    document.getElementById("roster-sort")?.addEventListener("change", (e) => {
      state.sort = e.target.value;
      onFilterChange();
    });

    document.getElementById("roster-reset")?.addEventListener("click", () => {
      state.side = "ALL";
      state.cat = "ALL";
      state.target = "ALL";
      state.query = "";
      state.sort = "default";
      state.mobileLimit = 12;
      state.userExpandedAll = false;
      document.getElementById("roster-search").value = "";
      document.getElementById("roster-sort").value = "default";
      syncUrl({ hashOverride: "#arsenal" });
      renderRoster({ scrollOnChange: true });
    });

    document.querySelectorAll("#matrix-tabs .filter-pill").forEach((btn) => {
      btn.addEventListener("click", () => renderMatrix(btn.dataset.matrix));
    });

    document.querySelectorAll("#mobile-pair-bar .filter-pill").forEach((btn) => {
      btn.addEventListener("click", () => {
        state.mobilePair = btn.dataset.pair;
        applyMobilePairVisibility();
      });
    });

    // React cleanly to desktop <-> mobile viewport transitions while keeping
    // any active filters and explicit "Show all" expansions intact.
    mobileMql.addEventListener("change", () => renderRoster());
  };

  const scrollTarget = (el, initial) => {
    if (!el) return;
    if (initial) {
      requestAnimationFrame(() => el.scrollIntoView({ behavior: "instant", block: "start" }));
    } else {
      el.scrollIntoView({ behavior: "instant", block: "start" });
    }
  };

  const applyHash = (initial = false, queryHasFilters = false) => {
    const h = location.hash.toLowerCase();

    if (h === "#battlefields") {
      location.replace("../battlefields/");
      return;
    }
    if (h === "#soundtrack") {
      location.replace("../battlefields/#soundtrack");
      return;
    }

    const sideMap = { "#meridian": "ME", "#kiln": "KI", "#choir": "VC" };
    if (sideMap[h]) {
      const side = sideMap[h];
      // Explicit query filters take precedence over a stale faction hash so
      // copied/reloaded filtered URLs always restore the exact roster state.
      if (initial && queryHasFilters) {
        renderDossier(["ME", "KI", "VC"].includes(state.side) ? state.side : side);
        scrollTarget(document.getElementById("arsenal"), true);
        return;
      }
      renderDossier(side);
      state.side = side;
      state.cat = "ALL";
      renderRoster();
      scrollTarget(document.getElementById("dossiers"), initial);
      return;
    }

    if (h.length > 1) {
      scrollTarget(document.getElementById(location.hash.slice(1)), initial);
    } else if (initial && queryHasFilters) {
      scrollTarget(document.getElementById("arsenal"), true);
    }
  };

  const applyInitialQuery = () => {
    const p = new URLSearchParams(location.search);
    const hasFilters = ["side", "cat", "target", "q", "sort"].some((k) => p.has(k));
    if (p.has("side")) state.side = p.get("side");
    if (p.has("cat")) state.cat = p.get("cat");
    if (p.has("target")) state.target = p.get("target");
    if (p.has("q")) {
      state.query = p.get("q");
      const input = document.getElementById("roster-search");
      if (input) input.value = state.query;
    }
    if (p.has("sort")) {
      state.sort = p.get("sort");
      const sel = document.getElementById("roster-sort");
      if (sel) sel.value = state.sort;
    }
    renderDossier(["ME", "KI", "VC"].includes(state.side) ? state.side : "ME");
    renderRoster();
    if (p.has("unit")) {
      openInspector(p.get("unit"));
    }
    return hasFilters;
  };

  fetch(new URL("../assets/catalog.json", document.baseURI))
    .then((r) => {
      if (!r.ok) throw new Error(`catalog HTTP ${r.status}`);
      return r.json();
    })
    .then((catalog) => {
      state.catalog = catalog;
      bindEvents();
      renderWarheadGuide();
      renderMatrix("units");
      renderSuperweapons();
      const hasFilters = applyInitialQuery();
      applyHash(true, hasFilters);
      window.addEventListener("hashchange", () => applyHash(false, false));
    })
    .catch((err) => {
      const panel = document.getElementById("dossier-panel");
      if (panel) panel.innerHTML = `<p>Could not load the Free Pack catalog (${esc(err.message)}).</p>`;
    });
})();
