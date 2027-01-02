# Declarative mod HUD widgets and world indicators

Add engine-rendered HUD trackers, modal choice cards, ground rings, unit badges/bars, and minimap markers or pings from [Gameplay Lua](../dev/lua-gameplay.md). The engine owns all layout, theme contrast, narrow-screen adaptation, and rendering; mods declare bounded typed records from deterministic simulation state.

[Gameplay Lua API](../dev/lua-gameplay.md) · [Doctrines and abilities](mod-actions.md) · [Mod packages](mod-packages.md) · [Author guide](mod-authoring.md) · [Manifest schema](../../data/schema/mod.schema.json)

## Enable HUD support in `mod.json`

Opt in per gameplay script with `"hud": true` inside `scripts` in `mod.json`.

```json
{
  "schema": 1,
  "name": "Beacon Hold",
  "rules": ["choices.jsonc"],
  "scripts": [
    {
      "file": "hud_mode.lua",
      "events": ["start", "mod_action"],
      "every": 15,
      "units": true,
      "hud": true
    }
  ]
}
```

* **`api_version` inference:** Setting `"hud": true` selects Gameplay API v2 automatically. Combining `"hud": true` with an explicit `"api_version": 1` fails manifest validation. Scripts without `"hud": true` never load the HUD prelude and keep their exact v1/v2 digests and save bytes unchanged.
* **Cosmetic isolation:** `scripts` (and therefore `hud`) are disallowed in `client_only: true`, `vfx`, and `tilesets` cosmetic packages. Layering local cosmetic ZIPs alongside a HUD gameplay mod never changes HUD records, choice validity, or simulation hashes.
* **Shared Lua modules:** Libraries loaded via `require("...")` ([Lua modules](mod-packages.md#lua-modules-and-shared-libraries)) inherit the calling script's `game.hud` capability, publisher namespace, and per-batch command budget. Modules have no independent HUD namespace or extra quota.
* **Supported match contexts:** HUD scripts run in standard local skirmishes, Watch games, saved games, replays, and shared ZIP multiplayer rooms — including HUD-only worlds with no `sim.general.mod_actions` catalogue. Deathmatch, the map viewer/sandbox, and unshared network rooms exclude gameplay scripts as usual.

## Lua API and queue semantics

Opted-in scripts receive three functions under `game.hud`:

| Call | Effect |
| --- | --- |
| `game.hud.set(id, record)` | Insert or completely replace the record at `id` in this script's namespace (including changing `kind` or `scope`). Partial patches are not supported. |
| `game.hud.remove(id)` | Remove the record at `id` in this script's namespace. Removing a missing key is a safe no-op. |
| `game.hud.clear()` | Remove every record owned by this script. Leaves other scripts' namespaces untouched. |

**Decode-at-batch-end queue semantics.** `game.hud.set(id, record)` appends a reference to `record` onto the private host command queue and decodes it only after the script returns. Always pass a **fresh table literal** to each `game.hud.set` call, and never mutate a queued record table or its `options` array later in the same batch. Surplus positional arguments (including trailing `nil`) are ignored; missing or `nil` required arguments fault at decode.

Records are keyed and displayed canonically by `(publisher, id)`, where `publisher` is the script's zero-based index (`0..3`) in the combined active mod list and `id` is a stable key matching `^[a-z][a-z0-9_-]{0,23}$` (1–24 ASCII bytes).

## Record schemas, tokens, and bounds

Every `game.hud.set` record must be a flat table matching one exact schema below:

* **Strict shape:** Required fields must be present with exact types (no numeric-to-string coercion, no extra/unknown fields, no non-string keys, no holes in `options`, no nested arbitrary tables, no cycles).
* **Required `scope`:** Either `"public"` (visible to all players and observers) or a valid zero-based **player house** integer (visible only to that house; does not include allies).
* **Labels (`label`):** 1–48 printable ASCII bytes (`0x20..=0x7E`) containing at least one non-space character. No control characters, newlines, rich text, file paths, raw colors, or coordinates.
* **Color tokens (`color`):** `"accent"`, `"good"`, `"warning"`, `"danger"`, or `"neutral"`. Defaults to `"neutral"` where optional; **required** on `ring`; not accepted on `objective` or `choice`.
* **Icon tokens (`icon`):** `"star"`, `"flag"`, `"shield"`, `"bolt"`, `"crate"`, `"clock"`, `"alert"`, or `"dot"`. Rendered by the engine as crisp outlined geometric glyphs (at most 32 filled rectangles each) with no external art dependency.

| `kind` | Category | Required fields | Optional fields | Bounds and rules |
| --- | --- | --- | --- | --- |
| `"objective"` | Screen row | `scope`, `label`, `status` | — | `status`: `"active"`, `"complete"`, or `"failed"`. One item per ID. |
| `"score"` | Screen row | `scope`, `label`, `value` | `cap`, `house`, `color` | `value`: `0..=1,000,000,000`. `cap`: `1..=1,000,000,000` with `value <= cap` (draws ticket bar and `%`). `house`: valid zero-based player house integer. |
| `"resource"` | Screen row | `scope`, `label`, `icon`, `value` | `cap`, `color` | `value`: `0..=1,000,000,000`. `cap`: `1..=1,000,000,000` with `value <= cap`. |
| `"timer"` | Screen row | `scope`, `label`, `ticks` | `color` | `ticks`: `1..=1,000,000` on set. Counts down in sim ticks; remains visible as `Done` at `0` until replaced or removed. |
| `"choice"` | Choice card | `scope`, `label`, `ticks`, `options` | — | `ticks`: `1..=1,000,000`. `options`: dense 1-based array of **2–4** unique registered `choice_only` action IDs. Requires `"mod_action"` subscription. |
| `"ring"` | World ring | `scope`, `x`, `y`, `radius`, `color` | `progress` | `(x, y)`: usable integer cell (`game.cell(x, y).usable`). `radius`: `1..=25` cells. `progress`: `0..=100` highlighted arc percentage. |
| `"badge"` | Unit attachment | `scope`, `unit`, `icon` | `pips`, `color` | `unit`: live on-map mobile unit handle from this batch (never a raw ID or same-batch `spawn_unit`/`transform` token). `pips`: `1..=8`. |
| `"bar"` | Unit attachment | `scope`, `unit`, `value`, `cap` | `color` | `unit`: live on-map mobile unit handle (no raw IDs or pending tokens). `value`: `0..=cap`, `cap`: `1..=1,000,000,000`. |
| `"marker"` | Radar entry | `scope`, `x`, `y`, `icon` | `color` | `(x, y)`: usable integer cell. Persistent minimap icon. |
| `"ping"` | Radar entry | `scope`, `x`, `y`, `icon`, `ticks` | `color` | `(x, y)`: usable integer cell. `ticks`: `1..=1,000,000`. Timed alert pulse; removed automatically at `0`. |

### Quotas and command budgets

Quotas are enforced **per publisher** at every queued command in order (after accounting for replacements and removals), so one script can never evict or starve another script's widgets:

| Category | Kinds included | Per publisher | Match maximum (4 scripts) |
| --- | --- | ---: | ---: |
| Screen rows | `objective`, `score`, `resource`, `timer` | 16 | 64 |
| Choice cards | `choice` | 8 | 32 |
| World rings | `ring` | 4 | 16 |
| Unit attachments | `badge`, `bar` | 16 | 64 |
| Radar entries | `marker`, `ping` | 8 | 32 |
| **Total records** | All 10 kinds | **52** | **208** |

* **Per-batch command budget:** Up to **64** HUD commands (`set`, `remove`, `clear`) per batch, also charged against the shared **128** aggregate gameplay command limit (alongside normal unit/house/world mutations and `game.notify`).
* **Read-only HUD batches:** A batch that only updates HUD records does not trigger v2 persistent world mutation caps, simulation RNG draws, or gameplay events.

## Tick timing, aging, and automatic pruning

All HUD timers, pings, and choice expirations are driven strictly by simulation ticks — never by client wall clocks:

* **Pauses with the simulation:** Pausing a local skirmish, pausing a replay, or waiting on a stalled lockstep peer freezes every timer, choice countdown, and ping pulse. Opening the options menu during a still-running multiplayer game follows simulation time.
* **Opening step (`start`) vs post-tick observability:** At the end of each simulation step (after orders apply and before `after_tick` scripts run), timed records decrement by 1 — **except** on the opening step (pre-step tick `0`), which skips aging while still running pruning. Both `start` (tick `0`) and post-tick publications are therefore first observable with their full `ticks` duration at their first completed tick boundary, then age once per subsequent step.
* **Order acceptance window:** Orders apply before countdown decrement, so `remaining == 1` still admits a choice order on that step and `remaining == 0` is never valid. No choice order can be submitted at tick `0` before the first completed boundary.
* **Recommended durations:** At fast game speeds, multiple simulation steps can run per rendered frame, and multiplayer rooms add lockstep input delay. Give interactive choice cards comfortable durations (for example `150`–`450` ticks, ~10–30 seconds at 15 ticks/s) rather than single-digit ticks. **Never republish a choice every tick to animate its timer** — the engine counts it down automatically, and every `set` allocates a new `offer_id` that invalidates any in-flight click.
* **Expiry behavior:**
  * `timer`: decrements to `0` and stays visible showing `Done` until replaced or removed.
  * `ping` and `choice`: automatically removed when `remaining` reaches `0`.
* **Automatic pruning:** At every tick boundary and after every script batch (including non-HUD scripts that mutate the world), the engine prunes:
  * `badge` and `bar` attachments whose unit died, despawned, entered a transport, or otherwise left live on-map status (no automatic reattachment on re-entry or `transform`; capturing the same live unit keeps the attachment subject to viewer visibility).
  * `ring`, `marker`, and `ping` anchors whose cell is no longer `usable` (for example after terrain or bridge-edge changes, with no automatic resurrection if repaired later).
  * `choice` cards whose target house is defeated/locked, or when the match is ending or ended. Publishing a structurally valid choice to an already ineligible house or ending match removes any prior record at that key and publishes nothing without faulting or allocating an `offer_id`.

## Choices and `choice_only` actions

Modal choice cards build directly on [mod actions](mod-actions.md) so every selection flows through synchronized `Order::ModAction` validation, costs, prerequisites, cooldowns, replays, and lockstep networking — never a side-channel RPC.

### Define `choice_only` actions in rules

Add `"choice_only": true` to global, untargeted actions in `sim.general.mod_actions.actions`:

```jsonc
{
  "schema": 1,
  "mode": "patch",
  "sim": {
    "general": {
      "mod_actions": {
        "resources": [
          { "id": "command", "label": "Command", "initial": 1, "cap": 10 }
        ],
        "actions": [
          {
            "id": "supply_drop",
            "label": "Reserve Supplies",
            "tooltip": "Gain 3 Command points immediately.",
            "choice_only": true,
            "kind": "ability",
            "target": "none",
            "effect": { "grant": { "id": "command", "amount": 3 } }
          },
          {
            "id": "field_overcharge",
            "label": "Field Overcharge",
            "tooltip": "Repair and boost your active vehicles via Lua.",
            "choice_only": true,
            "kind": "ability",
            "target": "none",
            "cost": { "credits": 100 },
            "effect": "custom"
          }
        ]
      }
    }
  }
}
```

Validation rules for `choice_only: true` (default `false`, omitted on serialization when `false`):

* Must be **global** (omit `actors`), have `"target": "none"`, and have **no `hotkey`**.
* Hidden from the ordinary **Actions** panel, hotkeys, and ordinary admission (if every action in the catalogue is `choice_only` and no legacy upgrades exist, the ordinary **Actions** toggle is hidden).
* Every option listed in a HUD `choice` record must have `"choice_only": true`. Ordinary non-`choice_only` actions cannot appear in choice cards, and `choice_only` actions cannot be submitted with plain `none` targeting.

### Offer IDs, scoping, and atomic consumption

* **Subscription required:** A script must subscribe to `"mod_action"` in `scripts[*].events` to publish any `choice` record, even when every option uses a native effect like `grant` or a doctrine modifier.
* **Unique monotonic `offer_id`:** Every newly staged `choice` allocates `last_offer_id + 1` across the match (never `0`, never reused after expiry, removal, consumption, replacement, or publisher fault; exhausting `u64::MAX` faults atomically). Even replacing a key with identical options allocates a fresh `offer_id`.
* **Public vs house scope:**
  * `"public"` shows the card to every player; the **first** eligible contender whose order applies wins and consumes the card atomically, and later contenders safely no-op.
  * A player house index (`0`, `1`, …) shows the card only to that house and accepts orders only from that house. To give every player their own independent pick, publish one house-scoped card per contender (for example `"perk_h0"`, `"perk_h1"`).
* **Atomic commit:** Submitting a choice sends `Order::ModAction` with `source = None` and `ModTarget::Choice { offer_id }`. The simulation runs the shared pure readiness and preflight gate at UI preview, admission, and apply. Only after every fallible check succeeds (live `offer_id`, active subscribed publisher, matching scope, option membership, funds, prerequisites, cooldown, charges, and effect validity) does it pay the cost, update usage, consume the entire choice card, emit one `mod_action` broadcast, and run any native effect in one atomic step. Refused orders spend nothing and leave the card selectable while still live.

### Handle `mod_action` choice broadcasts safely

When a choice card commits, the engine broadcasts one `mod_action` event to **all active `mod_action` subscribers** with:

| Field | Value for choice commits |
| --- | --- |
| `e.kind` | `"mod_action"` |
| `e.action_id` | Stable string ID of the chosen action (e.g. `"field_overcharge"`). |
| `e.house` | Zero-based index of the house that claimed the choice. |
| `e.target_kind` | `"none"` (no `source_id`, `target_id`, `x`, or `y`). |
| `e.choice_key` | Stable HUD record key (`id`) of the consumed choice card. |
| `e.choice_publisher` | One-based position of the publishing script in the combined active script list. |
| `e.choice_is_mine` | Recipient-specific boolean computed by the engine (`true` only for the script that published the card). |

> **Always check `if e.choice_is_mine then` before granting custom rewards.** Because every active `mod_action` listener receives the broadcast, checking `e.choice_is_mine` alongside `e.choice_key` and `e.action_id` guarantees that sibling or duplicate scripts in other ZIPs never double-award the same choice. Other listeners can still observe the event without granting rewards.

### Fault rollback and publisher retirement

If a script hits any runtime, validation, memory, or budget fault, the engine rolls back the **entire batch** — ordinary commands, HUD delta, tentative `last_offer_id` increments, `memory`, and PRNG state — disables that publisher for the rest of the match, and immediately retires all of its prior HUD records and live choice offers (preserving `last_offer_id` so retired IDs can never be reused). Other scripts keep running undisturbed. A fault while handling a `mod_action` broadcast never undoes the already-committed purchase or card consumption.

## Scoping, visibility, and observability

* **Presentation scope vs lockstep state:** Because Glasnost runs lockstep simulation, every peer executes the same gameplay scripts and holds the same canonical `World::mod_hud`. `scope` controls HUD presentation and choice authority — it is not cryptographic secrecy. Gameplay scripts can see the whole map, so avoid copying hidden enemy positions or secret counts into `"public"` labels unless your mode intends to reveal them.
* **Shroud, fog, cloak, and disguise filtering:**
  * `ring`: drawn only when the center cell is usable and explored/clear for the viewer (`shroud::explored` for a player, `Sight::clear` in Watch). Perimeter sampling uses at most 128 projected dots per ring and skips unusable or uncleared cells without leaking hidden terrain elevation.
  * `badge` and `bar`: grouped per unit and stacked above native unit brackets (up to 3 items plus `+N` overflow). Drawn only for live on-map units visible to the viewer — hidden, cloaked, fogged, or disguised enemy units suppress attachments automatically.
  * `marker` and `ping`: drawn strictly inside the active open radar image (before the native camera box and beacons) without mutating cached radar pixels, respecting the viewer's radar exploration/sight rules. Pings show a deterministic tick-backed halo pulse.
* **Observer views (Watch, spectator, replay, and post-defeat):** Strictly **public-only** and **read-only**. House-scoped records are filtered out before counting or paging. Public choice cards remain inspectable as read-only summaries and cannot be selected or submitted.

## Controls on desktop, narrow screens, and WebAssembly

All widgets render through the shared `DrawList` pipeline with CPU/GPU parity across native desktop, narrow/mobile viewports, and WebAssembly, using high-contrast theme tokens, outlines, and non-color status cues (`[ ]`, `[v]`, `[x]`, icons, and explicit numbers).

* **Desktop tracker:** Persistent compact panel titled **Mod** (or **Mod (Read-only)** in observer views) showing up to 6 rows per page, a `-` collapse button, and `<` / `>` page controls when more than one page exists. Placement coordinates automatically with countdown banners, radar, notices, status lines, and action/upgrade panels, collapsing to a summary pill if space is tight.
* **Narrow / mobile viewports:** Displays a touch-sized summary pill (`Mod (N)` with urgent timer when space permits, plus `Choices (N)` when offers are active). Tapping `Mod (N)` opens a centered paged detail sheet inside the safe viewport with guaranteed **Close** and `<` / `>` paging controls.
* **Choice attention button and modal:** Active choices appear as a highlighted attention button (`Mod Choices (N)` / `Choices (N)`) and never steal focus automatically. Opening the modal shows one offer per page with scope tag (`[Public]` / `[House]`), remaining ticks, option icons/labels, costs and current balance, readiness/reason, `?` for full wrapped tooltip details, and `<` / `>` / **Close** controls.
* **Modal isolation and stale-click protection:** Expanding HUD sheets or opening the choice modal closes competing expanded **Actions** / **Upgrades** panels and cancels armed targeting, drags, and selection boxes. While the choice modal is open, map/radar clicks, edge scroll, mouse wheel, pinch/pan/long-press gestures, and battlefield hotkeys are blocked; **Tab** / arrows move focus, **Enter** / **Space** confirm (with key-repeat suppression), and **Esc** or right-click closes the modal and restores focus. Pointer and touch taps verify exact press-to-release identity (`offer_id`, option, and layout/page) so stale taps on expired, closed, or replaced cards are safely swallowed.

## Complete synthetic example

This synthetic add-on layers on top of [Frost and Ember](mod-authoring.md#pick-a-starting-point) (or any skirmish ruleset) to demonstrate every HUD widget kind, `choice_only` actions, fresh table literals, and `e.choice_is_mine` handling.

Save `mod.json`:

```json
{
  "schema": 1,
  "name": "Beacon Hold HUD",
  "rules": ["choices.jsonc"],
  "scripts": [
    {
      "file": "hud_mode.lua",
      "events": ["start", "mod_action"],
      "every": 15,
      "units": true,
      "hud": true
    }
  ]
}
```

Save `choices.jsonc` beside it:

```jsonc
{
  "schema": 1,
  "mode": "patch",
  "sim": {
    "general": {
      "mod_actions": {
        "resources": [
          { "id": "beacon_pts", "label": "Beacon", "initial": 0, "cap": 100 }
        ],
        "actions": [
          {
            "id": "claim_supply",
            "label": "Beacon Supply",
            "tooltip": "Grant 15 Beacon resource immediately.",
            "choice_only": true,
            "kind": "ability",
            "target": "none",
            "effect": { "grant": { "id": "beacon_pts", "amount": 15 } }
          },
          {
            "id": "field_boost",
            "label": "Field Boost",
            "tooltip": "Spend 50 credits to repair and boost your lead unit.",
            "choice_only": true,
            "kind": "ability",
            "target": "none",
            "cost": { "credits": 50 },
            "effect": "custom"
          }
        ]
      }
    }
  }
}
```

Save `hud_mode.lua` beside them:

```lua
-- Demonstrates all 10 HUD kinds, fresh table literals, and choice_is_mine.
local function find_center()
    local mid = game.map.coordinate_side // 2
    if game.cell(mid, mid).usable then
        return mid, mid
    end
    local h0 = game.house(0)
    if h0 and h0.start_x and game.cell(h0.start_x, h0.start_y).usable then
        return h0.start_x, h0.start_y
    end
    return nil, nil
end

if game.tick == 0 then
    local cx, cy = find_center()
    if not cx then
        game.hud.clear()
        return
    end
    memory.cx = cx
    memory.cy = cy
    memory.score = { [0] = 0, [1] = 0 }
    memory.bonus = { [0] = 0, [1] = 0 }
    memory.offered = false

    game.hud.set("obj_hold", {
        kind = "objective",
        scope = "public",
        label = "Control the center beacon",
        status = "active",
    })
    game.hud.set("wave_timer", {
        kind = "timer",
        scope = "public",
        label = "Next doctrine drop",
        ticks = 150,
        color = "warning",
    })
    game.hud.set("zone_ring", {
        kind = "ring",
        scope = "public",
        x = cx,
        y = cy,
        radius = 5,
        color = "accent",
        progress = 0,
    })
    game.hud.set("zone_marker", {
        kind = "marker",
        scope = "public",
        x = cx,
        y = cy,
        icon = "flag",
        color = "accent",
    })
    game.hud.set("open_ping", {
        kind = "ping",
        scope = "public",
        x = cx,
        y = cy,
        icon = "alert",
        ticks = 90,
        color = "warning",
    })
    return
end

-- Handle choice card selections safely: always check e.choice_is_mine.
for _, e in ipairs(game.events) do
    if e.kind == "mod_action" and e.choice_is_mine then
        if e.choice_key == "drop_choice" and e.action_id == "field_boost" then
            local next_bonus = (memory.bonus[e.house] or 0) + 1
            if next_bonus > 5 then next_bonus = 5 end
            memory.bonus[e.house] = next_bonus
            for _, u in ipairs(game.units) do
                if u.owner == e.house then
                    unit.repair(u, 40)
                    unit.set_firepower(u, 125)
                    break
                end
            end
        end
    end
end

if not memory.cx then return end

local p0 = #game.units_in_radius(memory.cx, memory.cy, 5, { owner = 0, limit = 1 }) > 0
local p1 = #game.units_in_radius(memory.cx, memory.cy, 5, { owner = 1, limit = 1 }) > 0
if p0 and not p1 and memory.score[0] < 100 then
    memory.score[0] = memory.score[0] + 5
    if memory.score[0] > 100 then memory.score[0] = 100 end
elseif p1 and not p0 and memory.score[1] < 100 then
    memory.score[1] = memory.score[1] + 5
    if memory.score[1] > 100 then memory.score[1] = 100 end
end

-- Always pass fresh table literals to each game.hud.set call.
game.hud.set("score_p0", {
    kind = "score",
    scope = "public",
    label = "North Hold",
    value = memory.score[0],
    cap = 100,
    house = 0,
    color = "good",
})
game.hud.set("score_p1", {
    kind = "score",
    scope = "public",
    label = "South Hold",
    value = memory.score[1],
    cap = 100,
    house = 1,
    color = "danger",
})

local best = memory.score[0]
if memory.score[1] > best then best = memory.score[1] end
if game.cell(memory.cx, memory.cy).usable then
    game.hud.set("zone_ring", {
        kind = "ring",
        scope = "public",
        x = memory.cx,
        y = memory.cy,
        radius = 5,
        color = "accent",
        progress = best,
    })
end

-- House-scoped custom resource counter and unit attachments (live handles only).
local res_keys = { [0] = "res_bonus_0", [1] = "res_bonus_1" }
for h in range(0, 1) do
    game.hud.set(res_keys[h], {
        kind = "resource",
        scope = h,
        label = "Overcharges",
        icon = "bolt",
        value = memory.bonus[h] or 0,
        cap = 5,
        color = "accent",
    })
end

local lead = game.units[1]
if lead and lead.max_health > 0 then
    local hp = lead.health
    if hp < 0 then hp = 0 end
    if hp > lead.max_health then hp = lead.max_health end
    game.hud.set("lead_badge", {
        kind = "badge",
        scope = "public",
        unit = lead,
        icon = "star",
        pips = 3,
        color = "good",
    })
    game.hud.set("lead_bar", {
        kind = "bar",
        scope = "public",
        unit = lead,
        value = hp,
        cap = lead.max_health,
        color = "good",
    })
else
    game.hud.remove("lead_badge")
    game.hud.remove("lead_bar")
end

-- Publish one public choice offer once at tick >= 150 (never republish every tick).
if not memory.offered and game.tick >= 150 then
    memory.offered = true
    game.hud.set("drop_choice", {
        kind = "choice",
        scope = "public",
        label = "Beacon Doctrine Drop",
        ticks = 300,
        options = { "claim_supply", "field_boost" },
    })
end

if best >= 100 then
    game.hud.set("obj_hold", {
        kind = "objective",
        scope = "public",
        label = "Control the center beacon",
        status = "complete",
    })
end
```

Pack the three files with [`mod_tool pack`](mod-authoring.md#pack-the-files) and verify them alongside your base pack with [`mod_tool check`](mod-authoring.md#run-the-checker).

## Reuse for mission objectives (`#631`)

The objective checklist data model is decoupled from Lua so future campaign and mission systems (`#631`) can reuse it directly without pulling in gameplay scripting:

* **Simulation (`glasnost_sim::mod_hud`):** `Objective { label, status }`, `ObjectiveStatus::{Active, Complete, Failed}`, canonical `(publisher, id)` `Key`, `Scope`, and the ordered read-only iterator `mod_hud::objectives(w)` expose checklist items independently of Lua.
* **UI (`glasnost_ui::mod_hud`):** `ObjectiveRow { label, status }` and `lower_objective(&Objective) -> ObjectiveRow` lower simulation objectives into rendered tracker rows with zero Lua dependency. Mission code can project localized or mission-authored objectives directly into `ObjectiveRow` without spoofing a Lua publisher.
