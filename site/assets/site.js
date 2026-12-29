// SPDX-License-Identifier: GPL-3.0-or-later
// Shared interactive helpers for the Glasnost hosted site.

(() => {
  const rootPrefix = document.documentElement.dataset.root ?? "./";

  // Shared single-clip audio preview manager (exposed on window.glasnostAudio)
  let currentAudio = null;
  let currentButton = null;
  const stopAudio = () => {
    if (currentAudio) {
      currentAudio.pause();
      currentAudio.currentTime = 0;
      currentAudio = null;
    }
    if (currentButton) {
      currentButton.classList.remove("playing");
      currentButton.setAttribute("aria-pressed", "false");
      if (currentButton.dataset.idleLabel) {
        currentButton.textContent = currentButton.dataset.idleLabel;
      }
      currentButton = null;
    }
  };

  window.glasnostAudio = {
    toggle(src, btn, playingLabel = "■ Stop") {
      if (currentButton === btn) {
        stopAudio();
        return;
      }
      stopAudio();
      if (!btn.dataset.idleLabel) btn.dataset.idleLabel = btn.textContent;
      const audio = new Audio(new URL(src, document.baseURI).href);
      currentAudio = audio;
      currentButton = btn;
      btn.classList.add("playing");
      btn.setAttribute("aria-pressed", "true");
      btn.textContent = playingLabel;
      audio.addEventListener("ended", stopAudio, { once: true });
      audio.addEventListener("error", stopAudio, { once: true });
      audio.play().catch(stopAudio);
    },
    stop: stopAudio,
  };

  // Keyboard arrow navigation helper for ARIA tablists
  window.glasnostTablist = (container, selector, onActivate) => {
    if (!container) return;
    const tabs = () => [...container.querySelectorAll(selector)];
    container.addEventListener("keydown", (e) => {
      const list = tabs();
      const idx = list.indexOf(document.activeElement);
      if (idx < 0) return;
      let next = idx;
      if (e.key === "ArrowRight" || e.key === "ArrowDown") next = (idx + 1) % list.length;
      else if (e.key === "ArrowLeft" || e.key === "ArrowUp") next = (idx - 1 + list.length) % list.length;
      else if (e.key === "Home") next = 0;
      else if (e.key === "End") next = list.length - 1;
      else return;
      e.preventDefault();
      list[next].focus();
      onActivate(list[next]);
    });
  };

  // Mobile navigation drawer
  const toggle = document.querySelector("[data-nav-toggle]");
  const drawer = document.getElementById("mobile-drawer");
  if (toggle && drawer) {
    const closeDrawer = () => {
      drawer.classList.remove("open");
      toggle.setAttribute("aria-expanded", "false");
    };
    toggle.addEventListener("click", () => {
      const open = drawer.classList.toggle("open");
      toggle.setAttribute("aria-expanded", String(open));
    });
    drawer.querySelectorAll("a").forEach((a) => a.addEventListener("click", closeDrawer));
    document.addEventListener("keydown", (e) => {
      if (e.key === "Escape" && drawer.classList.contains("open")) closeDrawer();
    });
  }

  // Copy buttons for CLI code panels
  document.querySelectorAll("[data-copy-target]").forEach((btn) => {
    btn.hidden = false;
    btn.addEventListener("click", async () => {
      const pre = btn.closest(".code-panel")?.querySelector("pre");
      if (!pre) return;
      try {
        await navigator.clipboard.writeText(pre.innerText.trim());
        const prev = btn.textContent;
        btn.textContent = "Copied";
        setTimeout(() => {
          btn.textContent = prev;
        }, 1600);
      } catch {
        btn.textContent = "Copy manually";
      }
    });
  });

  // Hydrate commit SHA and pack download size from site.json
  fetch(new URL(`${rootPrefix}site.json`, document.baseURI), { cache: "no-cache" })
    .then((r) => (r.ok ? r.json() : null))
    .then((site) => {
      if (!site) return;
      if (site.commit) {
        const shortSha = site.commit.slice(0, 9);
        document.querySelectorAll("[data-source-commit]").forEach((a) => {
          const base = a.dataset.repoUrl || "https://github.com/egeozcan/glasnost";
          const path = a.dataset.sourcePath || "";
          const view = path && !path.endsWith("/") ? "blob" : "tree";
          a.href = `${base}/${view}/${site.commit}${path ? "/" + path : ""}`;
          if (a.dataset.showSha === "true") {
            a.textContent = `Source (${shortSha})`;
          }
        });
      }
      if (Array.isArray(site.pack)) {
        const mb = Math.round(site.pack.reduce((s, e) => s + (e.packed || 0), 0) / 1e6);
        if (mb > 0) {
          document.querySelectorAll("[data-pack-mb]").forEach((el) => {
            el.textContent = `~${mb} MB`;
          });
        }
      }
    })
    .catch(() => {});

  // Landing page Hero Spotlight switcher (Live Battlefield + 3 Factions)
  const spotlight = document.querySelector("[data-spotlight]");
  if (spotlight) {
    const SIDES = {
      BATTLE: {
        label: "Free Pack Showcase",
        accent: "var(--amber)",
        items: [
          {
            src: "assets/scenes/battle-temperate.png",
            thumb: "assets/scenes/battle-temperate.png",
            name: "Temperate Clash",
            role: "Free Pack Battlefield Art (Staged Assets)",
            desc: "Staged with Free Pack models: Prism Columns and Halo Tanks holding a paved crossing against Anvils.",
            spoken: false,
            audio: null,
          },
          {
            src: "assets/live-skirmish.png",
            thumb: "assets/live-skirmish.png",
            name: "Live WebGL2 Match",
            role: "Unretouched Browser Client Capture",
            desc: "Real Watch Mode skirmish running in WebGL2 with active bases, harvesters, radar, and HUD.",
            spoken: false,
            audio: null,
          },
          {
            src: "assets/scenes/choir-siege.png",
            thumb: "assets/scenes/choir-siege.png",
            name: "Urban Crystal Siege",
            role: "Free Pack Battlefield Art (Staged Assets)",
            desc: "Staged New Urban composition: self-healing Behemoths and The Cantor contesting crystal gems.",
            spoken: false,
            audio: null,
          },
          {
            src: "assets/scenes/naval-coastal.png",
            thumb: "assets/scenes/naval-coastal.png",
            name: "Land, Sea & Air",
            role: "Free Pack Battlefield Art (Staged Assets)",
            desc: "Staged coastal composition: Spireships, Ironbreakers, Volt Eels, barges, and Swifts over open water.",
            spoken: false,
            audio: null,
          },
        ],
      },
      ME: {
        label: "Meridian Compact",
        accent: "var(--meridian)",
        items: [
          { src: "assets/hero/MEHALO.png", thumb: "assets/units/MEHALO.png", name: "Halo Tank", role: "Heavy Beam Tank", desc: "“Halo is bright. Ring turning.”", spoken: true, audio: "assets/audio/voice-MEHALO.wav" },
          { src: "assets/hero/MEAUREL.png", thumb: "assets/units/MEAUREL.png", name: "Aurelie", role: "Hero Commando", desc: "“One clean beam. Lights out.”", spoken: true, audio: "assets/audio/voice-MEAUREL.wav" },
          { src: "assets/hero/MESTRK.png", thumb: "assets/units/MESTRK.png", name: "Storm Crown", role: "Strike Facility", desc: "Tier-3 strategic facility that charges the Halo Storm.", spoken: false, audio: null },
          { src: "assets/hero/HaloStorm.png", thumb: "assets/units/HaloStorm.png", name: "Halo Storm", role: "Strike Superweapon", desc: "Cascading cyan lightning strikes across a 10-cell sector.", spoken: false, audio: null },
        ],
      },
      KI: {
        label: "Kiln Combine",
        accent: "var(--kiln)",
        items: [
          { src: "assets/hero/KIANVIL.png", thumb: "assets/units/KIANVIL.png", name: "Anvil", role: "Twin-Barrel Heavy Tank", desc: "“Nothing moves us. Both barrels.”", spoken: true, audio: "assets/audio/voice-KIANVIL.wav" },
          { src: "assets/hero/KIFOREM.png", thumb: "assets/units/KIFOREM.png", name: "The Foreman", role: "Hero Commando", desc: "“Foreman on site. You are fired.”", spoken: true, audio: "assets/audio/voice-KIFOREM.wav" },
          { src: "assets/hero/KISTRK.png", thumb: "assets/units/KISTRK.png", name: "Rocket Furnace", role: "Strike Facility", desc: "Armored vertical silo launching the Furnace Rocket warhead.", spoken: false, audio: null },
          { src: "assets/hero/FurnaceRocket.png", thumb: "assets/units/FurnaceRocket.png", name: "Furnace Rocket", role: "Strike Superweapon", desc: "Ignites a towering fireball followed by blast damage and fallout.", spoken: false, audio: null },
        ],
      },
      VC: {
        label: "Verdant Choir",
        accent: "var(--choir)",
        items: [
          { src: "assets/hero/VCBEHEM.png", thumb: "assets/units/VCBEHEM.png", name: "Behemoth", role: "Heavy Siege Walker", desc: "“The ground knows us. The maw waits.”", spoken: true, audio: "assets/audio/voice-VCBEHEM.wav" },
          { src: "assets/hero/VCCANTOR.png", thumb: "assets/units/VCCANTOR.png", name: "The Cantor", role: "Psionic Hero", desc: "“Sing with me. Your mind is mine.”", spoken: true, audio: "assets/audio/voice-VCCANTOR.wav" },
          { src: "assets/hero/VCSTRK.png", thumb: "assets/units/VCSTRK.png", name: "Choir Loft", role: "Strike Facility", desc: "Resonant spire that channels the Grand Chorus strike.", spoken: false, audio: null },
          { src: "assets/hero/GrandChorus.png", thumb: "assets/units/GrandChorus.png", name: "Grand Chorus", role: "Strike Superweapon", desc: "Blasts structures while permanently converting nearby enemy units.", spoken: false, audio: null },
        ],
      },
    };

    const img = spotlight.querySelector("[data-spotlight-img]");
    const title = spotlight.querySelector("[data-spotlight-title]");
    const role = spotlight.querySelector("[data-spotlight-role]");
    const desc = spotlight.querySelector("[data-spotlight-desc]");
    const voiceBtn = spotlight.querySelector("[data-spotlight-voice]");
    const thumbs = spotlight.querySelector("[data-spotlight-thumbs]");
    const tabsWrap = spotlight.querySelector(".spotlight-tabs");
    const tabs = spotlight.querySelectorAll("[data-side]");
    let currentAudioSrc = null;

    const renderItem = (sideKey, idx) => {
      const side = SIDES[sideKey];
      const item = side.items[idx] ?? side.items[0];
      spotlight.style.borderTopColor = side.accent;
      img.src = `${rootPrefix}${item.src}`;
      img.alt = `${item.name} — ${item.role}`;
      title.textContent = item.name;
      role.textContent = sideKey === "BATTLE" ? item.role : `${side.label} · ${item.role}`;
      desc.textContent = item.desc;
      desc.classList.toggle("spoken", Boolean(item.spoken));
      currentAudioSrc = item.audio ? `${rootPrefix}${item.audio}` : null;
      if (voiceBtn) {
        voiceBtn.hidden = !currentAudioSrc;
        stopAudio();
      }
      tabs.forEach((t) => {
        const active = t.dataset.side === sideKey;
        t.classList.toggle("active", active);
        t.setAttribute("aria-selected", String(active));
        t.tabIndex = active ? 0 : -1;
      });
      thumbs.querySelectorAll(".spotlight-thumb").forEach((b, i) => {
        b.classList.toggle("active", i === idx);
        b.setAttribute("aria-pressed", String(i === idx));
      });
    };

    const renderSide = (sideKey) => {
      const side = SIDES[sideKey];
      thumbs.innerHTML = side.items
        .map(
          (item, i) =>
            `<button type="button" class="spotlight-thumb${i === 0 ? " active" : ""}" data-thumb="${i}" aria-pressed="${i === 0}" aria-label="Show ${item.name}">` +
            `<img src="${rootPrefix}${item.thumb}" alt="${item.name}" width="240" height="192" loading="lazy">` +
            `<span>${item.name}</span></button>`,
        )
        .join("");
      thumbs.querySelectorAll(".spotlight-thumb").forEach((b) => {
        b.addEventListener("click", () => renderItem(sideKey, Number(b.dataset.thumb)));
      });
      renderItem(sideKey, 0);
    };

    voiceBtn?.addEventListener("click", () => {
      if (currentAudioSrc) window.glasnostAudio.toggle(currentAudioSrc, voiceBtn, "■ Stop");
    });

    tabs.forEach((t) => t.addEventListener("click", () => renderSide(t.dataset.side)));
    window.glasnostTablist(tabsWrap, "[data-side]", (t) => renderSide(t.dataset.side));
    renderSide("BATTLE");
  }

  // Landing page full-width Gameplay Capture & Battlefield Art Switcher
  const sceneBox = document.querySelector("[data-gameplay-showcase]");
  if (sceneBox) {
    const SCENES = {
      live: {
        src: "assets/live-skirmish.png",
        alt: "Unretouched live WebGL2 capture of Glasnost running a Free Pack skirmish with base buildings, ore harvesters, minimap radar, and observer HUD",
        title: "Live WebGL2 Skirmish Capture (Watch Mode)",
        detail: "Unretouched capture from the actual browser client showing base construction, harvesters mining ore, full minimap radar, zoom controls, and real-time player comparison HUD.",
      },
      temperate: {
        src: "assets/scenes/battle-temperate.png",
        alt: "Free Pack battlefield art staged with Meridian Compact outpost and Kiln Combine armored column on Temperate terrain",
        title: "Temperate Clash (Staged Free Pack Art)",
        detail: "Staged with Free Pack models and terrain shaders: Meridian Compact Prism Columns, Halo Tanks, and Aurelie holding a paved crossing against twin-barrel Kiln Combine Anvils.",
      },
      urban: {
        src: "assets/scenes/choir-siege.png",
        alt: "Free Pack battlefield art staged on New Urban streets featuring Verdant Choir walkers and Meridian hovercraft",
        title: "Urban Crystal Siege (Staged Free Pack Art)",
        detail: "Staged with Free Pack New Urban city blocks and models: self-healing Verdant Choir Behemoths, Bile Snails, Dust Moths, and The Cantor contesting crystal beds.",
      },
      naval: {
        src: "assets/scenes/naval-coastal.png",
        alt: "Free Pack battlefield art staged along a Temperate shoreline with warships, amphibious barges, and aircraft",
        title: "Land, Sea & Air Assault (Staged Free Pack Art)",
        detail: "Staged coastal composition showing naval escorts, coastal siege warships, amphibious hover transports, and fixed-wing Swifts around a Kiln Combine shoreline fortress.",
      },
    };
    const tabsWrap = sceneBox.querySelector(".scene-switcher");
    const tabs = sceneBox.querySelectorAll("[data-scene]");
    const img = sceneBox.querySelector("[data-scene-img]");
    const capTitle = sceneBox.querySelector("[data-scene-title]");
    const capDetail = sceneBox.querySelector("[data-scene-detail]");

    const activate = (key) => {
      const s = SCENES[key] ?? SCENES.live;
      img.src = `${rootPrefix}${s.src}`;
      img.alt = s.alt;
      capTitle.textContent = s.title;
      capDetail.textContent = s.detail;
      tabs.forEach((t) => {
        const active = t.dataset.scene === key;
        t.classList.toggle("active", active);
        t.setAttribute("aria-selected", String(active));
        t.tabIndex = active ? 0 : -1;
      });
    };
    tabs.forEach((t) => t.addEventListener("click", () => activate(t.dataset.scene)));
    window.glasnostTablist(tabsWrap, "[data-scene]", (t) => activate(t.dataset.scene));
  }
})();
