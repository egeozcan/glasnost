# Give players doctrines and abilities

Use `sim.general.mod_actions` in a [rules patch](rules-files.md) to add buttons to a standard skirmish, or to back scripted [mod HUD choice cards](mod-hud.md#choices-and-choice_only-actions). A **doctrine** is a purchase for the whole house, once per match. An **ability** is repeatable and can belong to the house or to individual units and buildings. Players issue these actions as synchronized orders. Spectators can watch the results.

## Try a branching tree

This add-on uses the synthetic Rime and Kiln vehicles from [Frost and Ember](mod-authoring.md#pick-a-starting-point). Save these two files side by side and [pack them](mod-authoring.md#pack-the-files). Enable Frost and Ember first, then this ZIP.

Use this `mod.json`.

```json
{"schema":1,"name":"Signal Corps","rules":["signals.jsonc"]}
```

Save this as `signals.jsonc`.

```jsonc
{
  "schema": 1,
  "mode": "patch",
  "sim": {
    "general": {
      "mod_actions": {
        "xp_per_kill": 3,
        "resources": [
          {"id":"signal","label":"Signal","initial":1,"cap":9,"per_enemy_kill":2}
        ],
        "actions": [
          {
            "id":"network","label":"Field network","kind":"doctrine","target":"none",
            "hotkey":"n","tooltip":"Gain 3 Signal and open both branches.",
            "cost":{"credits":75},"effect":{"grant":{"id":"signal","amount":3}}
          },
          {
            "id":"scouts","label":"Scouts","kind":"doctrine","target":"none",
            "requires":["network"],"exclusive_group":"training",
            "effect":{"speed":{"percent":12,"types":[
              {"kind":"vehicle","type":"Rime"},{"kind":"vehicle","type":"Kiln"}
            ]}}
          },
          {
            "id":"gunners","label":"Gunners","kind":"doctrine","target":"none",
            "requires":["network"],"exclusive_group":"training",
            "effect":{"firepower":{"percent":15,"types":[
              {"kind":"vehicle","type":"Rime"},{"kind":"vehicle","type":"Kiln"}
            ]}}
          },
          {
            "id":"scan","label":"Scout scan","kind":"ability","target":"cell",
            "requires":["scouts"],"hotkey":"s","cooldown_ticks":90,
            "icon":[
              "000001100000","000001100000","000111111000","001001100100",
              "111111111111","111111111111","001001100100","000111111000",
              "000001100000","000001100000"
            ],
            "cost":{"resource":{"id":"signal","amount":2}},
            "effect":{"reveal":{"radius":5}}
          },
          {
            "id":"patch","label":"Field repair","kind":"ability","target":"self",
            "actors":[{"kind":"vehicle","type":"Rime"},{"kind":"vehicle","type":"Kiln"}],
            "charges":2,"cooldown_ticks":60,"cost":{"xp":3},
            "effect":{"heal":{"amount":45}}
          }
        ]
      }
    }
  }
}
```

Open **Actions** to see house actions. Select a single unit or building to include its abilities. Choose a row or press its letter while the list has focus. Use **?** to read the details and **Back** to return to the list. While reading details, action shortcuts do nothing and stay reserved so they cannot issue ordinary unit orders.

Start with at least 75 credits. Buy **Field network**, then **Scouts**. **Gunners** is now locked. Use **Scout scan** on shrouded ground twice, waiting 90 simulation ticks between uses. Each scan spends two of your four Signal. After a credited enemy mobile kill, select one damaged vehicle and try **Field repair**. Each vehicle has its own two uses and timer.

## Write a catalogue

Use one to 64 actions in display order. Their zero-based positions become compact order IDs. Use the stable string IDs in prerequisites and scripts. Action IDs, resource IDs and exclusive group names use 1–32 ASCII characters, starting with a lowercase letter, followed by lowercase letters, digits, underscores or hyphens. Keep action IDs unique and resource IDs unique.

Later layers replace the **entire** `actions` or `resources` array whenever they supply it. There is no merging by ID or `+` / `-` operation. Omitting an array from a patch preserves the previous array. Check the [combined ZIPs in order](mod-authoring.md#run-the-checker) to catch references broken by later patches. Reordering actions changes compact IDs and the simulation hash. The hash also covers labels, icons and other presentation fields. A patch with `"mod_actions": null` removes the catalogue.

| Field | What to provide |
| --- | --- |
| `id`, `label` | Stable ID and 1–32 printable ASCII characters for the panel label. Resource labels follow the same rule. |
| `kind`, `target`, `effect` | Required. Choose `doctrine` or `ability`, one target mode and one effect below. Doctrines always use `none`. |
| `tooltip`, `icon`, `hotkey` | Optional. Up to 128 printable ASCII characters, ten strings of twelve binary digits each (1 draws in the theme colour), and a unique lowercase letter while the panel has focus. Omit the icon for a default glyph. |
| `choice_only` | Optional boolean (default `false`; omitted when `false`). Requires a global action (no `actors`), `"target": "none"`, and no `hotkey`. Hides the action from the ordinary **Actions** panel, hotkeys, and ordinary admission so it can only be selected through a live [mod HUD choice card](mod-hud.md#choices-and-choice_only-actions). If every action in the catalogue is `choice_only` and no legacy upgrades exist, the ordinary **Actions** toggle is hidden. |
| `actors` | Omit for a global button. For an ability, supply 1–16 distinct type references. Select exactly one owned matching actor to see its buttons. |
| `requires` | Up to eight distinct doctrine IDs. The house needs all of them. Forward references work. Cycles, missing IDs and mutually exclusive ancestors fail validation. |
| `exclusive_group` | Optional for doctrines only. Buying one locks out all other members of the group. |
| `cooldown_ticks`, `charges` | Abilities can wait 0–1,000,000 ticks (default 0) and have 1–255 lifetime uses (default unlimited). Use at tick *t* with cooldown *n* allows reuse at *t + n*. Capture preserves an actor’s usage. |
| `cost` | Omit for a free action or choose one price, e.g. `{"credits":75}`, `{"xp":3}` or `{"resource":{"id":"signal","amount":2}}`. Amounts are positive integers up to 1,000,000,000. |

A type reference has a `kind` of `infantry`, `vehicle`, `aircraft` or `building`, and the exact registered name in `type`. For example, a repair station could use the following fields in an ability if your mod registers a building named Relay.

```json
{
  "id":"mend","label":"Mend","kind":"ability",
  "actors":[{"kind":"building","type":"Relay"}],
  "target":"unit","relation":"ally","range":6,
  "effect":{"heal":{"amount":35}}
}
```

### XP and currencies

Set `xp_per_kill` to 1–999 for XP purchases, or inherit it from [skirmish upgrades](rules-files.md#skirmish-upgrades). When both are set, the rates must agree. Both systems spend the same house XP. The first credited destruction of an enemy player's mobile unit awards XP and each resource's `per_enemy_kill` once.

Define up to eight resources. Each needs an ID, a label and a positive `cap` up to 1,000,000,000. Optional `initial` and `per_enemy_kill` default to zero. The initial balance and any cost in that currency must fit the cap. A reward can be as large as 1,000,000,000 and stops at the cap.

### Targets and effects

Use `none` for an immediate untargeted button or `self` for the selected actor. A `cell` requires a map pick. A `unit` can be a mobile or building and requires one `relation` of `own`, `ally` (another allied house) or `enemy`. Only actor abilities targeting cells or units take a required `range` of 0–512 whole cells, measured between current cell anchors, using a building's top-left cell. Global abilities have map-wide reach.

| Effect | Requirements |
| --- | --- |
| `{"speed":{"types":[{"kind":"vehicle","type":"Rime"}],"percent":8}}` | Doctrine for drive or hover vehicles. |
| `{"firepower":{"types":[{"kind":"vehicle","type":"Kiln"}],"percent":10}}` | Doctrine for positive shot damage after veteran modifiers. Healing is unaffected. |
| `{"discount":{"kind":"infantry","percent":7}}` | Doctrine for a production kind or a `types` list instead of `kind`. A building bundled with a free unit is excluded from a kind discount and cannot be listed individually. Bundled components keep their ordinary prices. |
| `{"grant":{"id":"signal","amount":3}}` | Untargeted reward. Positive amount up to 1,000,000,000. The grant must increase the balance after payment. |
| `{"heal":{"amount":45}}` | Self, own or allied damaged object. Restores 1–2,147,483,647 hit points up to full health. |
| `{"reveal":{"radius":5}}` | Cell, including shrouded cells. Radius 1–10 cells. |
| `{"weapon":{"name":"Flare"}}` | Cell or enemy unit. Exact weapon from `sim.weapons`. Ordinary triggers require a resolved warhead, nonzero damage and a non-inert map. Firer-dependent specials are unsupported. Disarm requires a unit carrying a bomb. A valid detonation may miss. |
| `{"spawn":{"unit":{"kind":"vehicle","type":"Rime"}}}` | Clear, explored ground cell for one positive-strength walking infantry or unrestricted drive vehicle. No overlays, bridges, occupants or movement claims. The unit plus initial descendants may total at most 16 objects. |
| `"custom"` | Any otherwise valid target. Broadcast to [gameplay Lua](../dev/lua-gameplay.md) subscribers. |

Passive modifiers accept 1–64 distinct types per list and 1–50 whole percent. Benefits add within each category, including legacy upgrades, up to 50%. A speed doctrine, an infantry kind discount and a vehicle list discount with matching XP prices can express the three legacy benefits. Keep the legacy offers for their existing computer purchase priority.

Every successful action emits a `mod_action` event, including native effects. A custom effect requires at least one configured subscriber across the active mods and an active listener when the order runs. All listeners receive the broadcast. A listener can ignore an ID or fault without refunding the order. Future custom actions cost nothing and do nothing if all listeners have faulted.

The simulation rechecks ownership, resources, target visibility and other requirements when applying the order. A target can become invalid between click and execution. Only reveal can pick unexplored ground. Hidden occupants and reservations can block reinforcement even when the cursor looks valid. Refused actions spend no currency, charge or cooldown.

Plan for one pending action per player and 16 globally per tick. Action games allow 4,096 live objects including off-map children, 8,192 creation attempts counted by objects during setup, and 4,096 scripted creations per step shared with other capped creation paths. Up to 4,096 actor and ability pairs can track charges or active cooldowns at once.
