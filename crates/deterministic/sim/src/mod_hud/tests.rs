//! Unit tests for `sim::mod_hud` bounds, serialization, validation,
//! batch staging/commit, pruning, fault isolation, and `#631` objectives (#634).

use glasnost_map::CellXY;
use glasnost_rules::mod_actions::{Action, ActionKind, Effect, ModActions, Resource, TargetKind};

use super::*;
use crate::deathmatch::Mode;
use crate::mod_actions;
use crate::rules::Kind;
use crate::{objects, save, testkit, upgrades};

// nocite: design: #634 synthetic player house IDs
const A: HouseId = HouseId(0);
// nocite: design: #634 synthetic player house IDs
const B: HouseId = HouseId(1);

fn choice_action(id: &str) -> Action {
    Action {
        id: id.into(),
        label: id.into(),
        tooltip: None,
        icon: None,
        hotkey: None,
        choice_only: true,
        kind: ActionKind::Ability,
        actors: vec![],
        requires: vec![],
        exclusive_group: None,
        cost: None,
        cooldown_ticks: 0,
        charges: None,
        target: TargetKind::None,
        relation: None,
        range: None,
        effect: Effect::Custom,
    }
}

// nocite: design: #634 synthetic test world fixture
fn hud_world(with_actions: bool) -> World {
    let mut r = testkit::ruleset();
    if with_actions {
        let mut ordinary = choice_action("ordinary");
        ordinary.choice_only = false;
        r.sim.general.mod_actions = Some(ModActions {
            xp_per_kill: None,
            actions: vec![
                choice_action("opt_a"),
                choice_action("opt_b"),
                choice_action("opt_c"),
                choice_action("opt_d"),
                ordinary,
            ],
            resources: vec![Resource {
                id: "fuel".into(),
                label: "Fuel".into(),
                initial: 0,
                cap: 100, // nocite: design: #634 synthetic resource cap
                per_enemy_kill: 0,
            }],
        });
    }
    let mut w = testkit::game_with(&r, 32, 7); // nocite: design: #634 synthetic map size and seed
    w.econ.end.active = true;
    w.tick = 1;
    upgrades::start(&mut w);
    mod_actions::start(&mut w);
    w.mod_hud = Some(Box::new(State::new(0b0011, 0b0001))); // nocite: design: #634 synthetic masks
    w
}

fn usable_cell(w: &World) -> CellXY {
    let c = testkit::mid(32, 0, 0); // nocite: design: #634 synthetic map size
    assert!(w.cells.usable(c));
    c
}

// nocite: design: #634 key and label syntax boundaries
#[test]
fn key_and_label_validation_enforces_exact_bounds() {
    assert!(valid_key("a"));
    assert!(valid_key("a0_-z"));
    assert!(valid_key(&"a".repeat(MAX_KEY_BYTES)));
    assert!(!valid_key(""));
    assert!(!valid_key(&"a".repeat(MAX_KEY_BYTES + 1)));
    assert!(!valid_key("0abc"));
    assert!(!valid_key("Aabc"));
    assert!(!valid_key("_abc"));
    assert!(!valid_key("a.b"));
    assert!(!valid_key("a b"));

    assert!(valid_label("A"));
    assert!(valid_label(" Capture Point #1 "));
    assert!(valid_label(&"X".repeat(MAX_LABEL_BYTES)));
    assert!(!valid_label(""));
    assert!(!valid_label("   "));
    assert!(!valid_label(&"X".repeat(MAX_LABEL_BYTES + 1)));
    assert!(!valid_label("line\nbreak"));
    assert!(!valid_label("tab\there"));
    assert!(!valid_label("non-ascii \u{00E9}"));
}

// nocite: design: #634 maximal 208-record state fits well inside 64 KiB and round-trips
#[test]
fn maximal_208_record_encoding_fits_in_save_cap_and_round_trips() {
    let max_label = "L".repeat(MAX_LABEL_BYTES);
    let mut state = State::new(MAX_PUBLISHER_MASK, MAX_PUBLISHER_MASK);
    let mut offer_id = u64::MAX - (MAX_PUBLISHERS * MAX_CHOICES) as u64;
    for pub_idx in 0..MAX_PUBLISHERS as u8 {
        for i in 0..MAX_SCREEN_ROWS {
            let id = format!("s{i:02}_{}", "x".repeat(MAX_KEY_BYTES - 4));
            assert_eq!(id.len(), MAX_KEY_BYTES);
            state.records.insert(
                Key {
                    publisher: pub_idx,
                    id,
                },
                Record {
                    scope: Scope::House(HouseId(255)),
                    kind: RecordKind::Resource {
                        label: max_label.clone(),
                        icon: IconToken::Crate,
                        value: MAX_VALUE,
                        cap: Some(MAX_VALUE),
                        color: ColorToken::Warning,
                    },
                },
            );
        }
        for i in 0..MAX_CHOICES {
            offer_id += 1;
            let id = format!("c{i:02}_{}", "y".repeat(MAX_KEY_BYTES - 4));
            state.records.insert(
                Key {
                    publisher: pub_idx,
                    id,
                },
                Record {
                    scope: Scope::House(HouseId(255)),
                    kind: RecordKind::Choice(ChoiceOffer {
                        offer_id,
                        label: max_label.clone(),
                        remaining: MAX_TICKS,
                        options: vec![60, 61, 62, 63],
                    }),
                },
            );
        }
        for i in 0..MAX_RINGS {
            let id = format!("r{i:02}_{}", "r".repeat(MAX_KEY_BYTES - 4));
            state.records.insert(
                Key {
                    publisher: pub_idx,
                    id,
                },
                Record {
                    scope: Scope::Public,
                    kind: RecordKind::Ring {
                        cell: CellXY::new(511, 511),
                        radius: MAX_RING_RADIUS,
                        color: ColorToken::Danger,
                        progress: Some(MAX_RING_PROGRESS),
                    },
                },
            );
        }
        for i in 0..MAX_UNIT_ATTACHMENTS {
            let id = format!("u{i:02}_{}", "u".repeat(MAX_KEY_BYTES - 4));
            state.records.insert(
                Key {
                    publisher: pub_idx,
                    id,
                },
                Record {
                    scope: Scope::Public,
                    kind: RecordKind::Bar {
                        unit: ObjectId(u32::MAX),
                        value: MAX_VALUE,
                        cap: MAX_VALUE,
                        color: ColorToken::Good,
                    },
                },
            );
        }
        for i in 0..MAX_RADAR_ENTRIES {
            let id = format!("m{i:02}_{}", "m".repeat(MAX_KEY_BYTES - 4));
            state.records.insert(
                Key {
                    publisher: pub_idx,
                    id,
                },
                Record {
                    scope: Scope::Public,
                    kind: RecordKind::Ping {
                        cell: CellXY::new(511, 511),
                        icon: IconToken::Alert,
                        remaining: MAX_TICKS,
                        color: ColorToken::Accent,
                    },
                },
            );
        }
    }
    state.last_offer_id = offer_id;
    assert_eq!(state.records.len(), MAX_TOTAL_RECORDS);

    let bytes = postcard::to_allocvec(&Some(&state)).unwrap();
    assert!(
        bytes.len() < MAX_HUD_SAVE_BYTES,
        "208 maximal records encoded to {} bytes (limit {MAX_HUD_SAVE_BYTES})",
        bytes.len()
    );
    let decoded: Option<State> = postcard::from_bytes(&bytes).unwrap();
    assert_eq!(decoded.as_ref(), Some(&state));
    assert_eq!(postcard::to_allocvec(&decoded).unwrap(), bytes);

    // 209th record must be refused by the bounded map deserializer.
    let mut oversized = state;
    oversized.records.insert(
        Key {
            publisher: 0,
            id: "extra".into(),
        },
        Record {
            scope: Scope::Public,
            kind: RecordKind::Objective(Objective {
                label: "Too many".into(),
                status: ObjectiveStatus::Active,
            }),
        },
    );
    let oversized_bytes = postcard::to_allocvec(&oversized).unwrap();
    assert!(postcard::from_bytes::<State>(&oversized_bytes).is_err());
}

// nocite: design: #634 non-canonical map order, duplicate keys, oversized strings & options fail closed
#[test]
fn codec_rejects_noncanonical_order_duplicates_and_oversized_fields() {
    let rec = Record {
        scope: Scope::Public,
        kind: RecordKind::Objective(Objective {
            label: "Hold".into(),
            status: ObjectiveStatus::Active,
        }),
    };
    let k1 = Key {
        publisher: 0,
        id: "alpha".into(),
    };
    let k2 = Key {
        publisher: 0,
        id: "beta".into(),
    };
    // Out-of-order keys (beta before alpha) and duplicate keys (beta, beta).
    for second in [&k1, &k2] {
        let raw = (0b1u8, 0b1u8, 0u8, 0u64, vec![(&k2, &rec), (second, &rec)]);
        let bytes = postcard::to_allocvec(&raw).unwrap();
        assert!(postcard::from_bytes::<State>(&bytes).is_err());
    }

    // Oversized key (> 24 bytes).
    let long_key_raw = (0u8, "a".repeat(MAX_KEY_BYTES + 1));
    assert!(postcard::from_bytes::<Key>(&postcard::to_allocvec(&long_key_raw).unwrap()).is_err());

    // Oversized label (> 48 bytes).
    let long_label_raw = ("X".repeat(MAX_LABEL_BYTES + 1), ObjectiveStatus::Active);
    assert!(
        postcard::from_bytes::<Objective>(&postcard::to_allocvec(&long_label_raw).unwrap())
            .is_err()
    );

    // Oversized choice options (> 4 options).
    let long_opts_raw = (1u64, "Pick", 10u32, vec![0u8, 1, 2, 3, 4]);
    assert!(
        postcard::from_bytes::<ChoiceOffer>(&postcard::to_allocvec(&long_opts_raw).unwrap())
            .is_err()
    );
}

// nocite: design: #634 per-step category caps, replacements, removals, clears, and atomic staging
#[test]
fn stage_batch_enforces_caps_in_order_and_never_mutates_world_on_error() {
    let mut w = hud_world(true);
    let cell = usable_cell(&w);

    // Fill all 4 ring slots, then replace one, remove one, add another -> succeeds.
    let mut ops = Vec::new();
    for i in 0..MAX_RINGS {
        ops.push(HudOp::Set {
            id: format!("r{i}"),
            record: RecordInput {
                scope: Scope::Public,
                kind: RecordKindInput::Ring {
                    cell,
                    radius: 3,
                    color: ColorToken::Accent,
                    progress: Some(50),
                },
            },
        });
    }
    // Replacing an existing ring key while at cap (4) is valid.
    ops.push(HudOp::Set {
        id: "r0".into(),
        record: RecordInput {
            scope: Scope::Public,
            kind: RecordKindInput::Ring {
                cell,
                radius: 5,
                color: ColorToken::Good,
                progress: None,
            },
        },
    });
    // Removing one frees a slot for r4.
    ops.push(HudOp::Remove("r1".into()));
    ops.push(HudOp::Set {
        id: "r4".into(),
        record: RecordInput {
            scope: Scope::Public,
            kind: RecordKindInput::Ring {
                cell,
                radius: 2,
                color: ColorToken::Warning,
                progress: Some(100),
            },
        },
    });
    let staged = stage_batch(&w, 0, &ops).unwrap();
    commit_batch(&mut w, staged);
    assert_eq!(records(&w).count(), 4);

    // Adding a 5th ring without freeing one fails without mutating world.
    let hash_before = save::state_hash(&w);
    let err = stage_batch(
        &w,
        0,
        &[HudOp::Set {
            id: "r5".into(),
            record: RecordInput {
                scope: Scope::Public,
                kind: RecordKindInput::Ring {
                    cell,
                    radius: 1,
                    color: ColorToken::Danger,
                    progress: None,
                },
            },
        }],
    )
    .unwrap_err();
    assert_eq!(err, HudBatchError::CategoryLimitExceeded(Category::Ring));
    assert_eq!(save::state_hash(&w), hash_before);

    // Replacing a ring key with an objective frees a ring slot so a new ring fits.
    let staged = stage_batch(
        &w,
        0,
        &[
            HudOp::Set {
                id: "r0".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Objective(Objective {
                        label: "Hold center".into(),
                        status: ObjectiveStatus::Active,
                    }),
                },
            },
            HudOp::Set {
                id: "r5".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Ring {
                        cell,
                        radius: 4,
                        color: ColorToken::Neutral,
                        progress: None,
                    },
                },
            },
        ],
    )
    .unwrap();
    commit_batch(&mut w, staged);
    assert_eq!(records(&w).count(), 5);

    // Publisher 1 has an independent namespace; Clear only affects publisher 0.
    let p1 = stage_batch(
        &w,
        1,
        &[HudOp::Set {
            id: "r0".into(),
            record: RecordInput {
                scope: Scope::House(B),
                kind: RecordKindInput::Objective(Objective {
                    label: "P1 Objective".into(),
                    status: ObjectiveStatus::Complete,
                }),
            },
        }],
    )
    .unwrap();
    commit_batch(&mut w, p1);
    assert_eq!(objectives(&w).count(), 2);

    let clear_p0 = stage_batch(&w, 0, &[HudOp::Clear]).unwrap();
    commit_batch(&mut w, clear_p0);
    let objs: Vec<_> = objectives(&w).collect();
    assert_eq!(objs.len(), 1);
    assert_eq!(objs[0].0.publisher, 1);
    assert_eq!(objs[0].1, Scope::House(B));
    assert_eq!(objs[0].2.status, ObjectiveStatus::Complete);
}

// nocite: design: #634 ineligible choice removes prior key without faulting or allocating ID,
// while same-commit eligibility loss prunes without rewinding last_offer_id
#[test]
fn choice_ineligibility_overflow_and_fault_preserve_monotonic_offer_id() {
    let mut w = hud_world(true);

    // Publisher 1 is NOT subscribed to ModAction -> choice rejected.
    let err = stage_batch(
        &w,
        1,
        &[HudOp::Set {
            id: "pick".into(),
            record: RecordInput {
                scope: Scope::Public,
                kind: RecordKindInput::Choice {
                    label: "Pick".into(),
                    remaining: 10,
                    options: vec![0, 1],
                },
            },
        }],
    )
    .unwrap_err();
    assert_eq!(err, HudBatchError::UnsubscribedChoice);

    // Publisher 0 publishes an objective at "pick", then house B is defeated.
    let s1 = stage_batch(
        &w,
        0,
        &[HudOp::Set {
            id: "pick".into(),
            record: RecordInput {
                scope: Scope::House(B),
                kind: RecordKindInput::Objective(Objective {
                    label: "Old".into(),
                    status: ObjectiveStatus::Active,
                }),
            },
        }],
    )
    .unwrap();
    commit_batch(&mut w, s1);
    w.houses[usize::from(B.0)].econ.result.defeated = true;

    // Structurally valid choice for defeated house B removes old key, publishes nothing,
    // does not fault, and allocates NO offer ID.
    let s2 = stage_batch(
        &w,
        0,
        &[HudOp::Set {
            id: "pick".into(),
            record: RecordInput {
                scope: Scope::House(B),
                kind: RecordKindInput::Choice {
                    label: "Late pick".into(),
                    remaining: 10,
                    options: vec![0, 1],
                },
            },
        }],
    )
    .unwrap();
    assert_eq!(s2.last_offer_id(), 0);
    commit_batch(&mut w, s2);
    assert!(w.mod_hud.as_ref().unwrap().records.is_empty());
    assert_eq!(w.mod_hud.as_ref().unwrap().last_offer_id, 0);

    // Still-invalid option list on defeated house MUST fault (validate shape before eligibility).
    let err = stage_batch(
        &w,
        0,
        &[HudOp::Set {
            id: "pick".into(),
            record: RecordInput {
                scope: Scope::House(B),
                kind: RecordKindInput::Choice {
                    label: "Bad".into(),
                    remaining: 10,
                    options: vec![0, 4], // 4 is not choice_only
                },
            },
        }],
    )
    .unwrap_err();
    assert_eq!(err, HudBatchError::InvalidChoiceOption);

    // Eligible choice allocates offer_id = 1; if match ends before commit_batch runs
    // (same-batch victory action), commit_batch prunes the card WITHOUT rewinding last_offer_id.
    let s3 = stage_batch(
        &w,
        0,
        &[HudOp::Set {
            id: "pick".into(),
            record: RecordInput {
                scope: Scope::House(A),
                kind: RecordKindInput::Choice {
                    label: "Perk".into(),
                    remaining: 10,
                    options: vec![0, 1],
                },
            },
        }],
    )
    .unwrap();
    assert_eq!(s3.last_offer_id(), 1);
    w.econ.end.committed = true;
    commit_batch(&mut w, s3);
    assert!(w.mod_hud.as_ref().unwrap().records.is_empty());
    assert_eq!(w.mod_hud.as_ref().unwrap().last_offer_id, 1);

    // Re-open match, test u64::MAX overflow fails atomically.
    w.econ.end.committed = false;
    w.mod_hud.as_mut().unwrap().last_offer_id = u64::MAX;
    let err = stage_batch(
        &w,
        0,
        &[HudOp::Set {
            id: "pick".into(),
            record: RecordInput {
                scope: Scope::House(A),
                kind: RecordKindInput::Choice {
                    label: "Overflow".into(),
                    remaining: 10,
                    options: vec![0, 1],
                },
            },
        }],
    )
    .unwrap_err();
    assert_eq!(err, HudBatchError::OfferIdOverflow);

    // Faulting publisher 0 clears its active bit & records, retains last_offer_id.
    w.mod_hud.as_mut().unwrap().last_offer_id = 5;
    let s4 = stage_batch(
        &w,
        0,
        &[HudOp::Set {
            id: "obj".into(),
            record: RecordInput {
                scope: Scope::Public,
                kind: RecordKindInput::Objective(Objective {
                    label: "Active".into(),
                    status: ObjectiveStatus::Active,
                }),
            },
        }],
    )
    .unwrap();
    commit_batch(&mut w, s4);
    fault_publisher(&mut w, 0);
    let hud = w.mod_hud.as_ref().unwrap();
    assert_eq!(hud.active_mask, 0b0010);
    assert!(hud.records.is_empty());
    assert_eq!(hud.last_offer_id, 5);
    assert_eq!(
        stage_batch(&w, 0, &[]).unwrap_err(),
        HudBatchError::InactivePublisher
    );
}

// nocite: design: #634 save validation rejects malformed/tampered HUD states across all invariants
#[test]
fn validate_rejects_all_malformed_and_stale_hud_states() {
    let mut w = hud_world(true);
    let cell = usable_cell(&w);
    let unit = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, cell, 0);
    let staged = stage_batch(
        &w,
        0,
        &[
            HudOp::Set {
                id: "t".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Timer {
                        label: "Wave".into(),
                        remaining: 5,
                        color: ColorToken::Accent,
                    },
                },
            },
            HudOp::Set {
                id: "r".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Ring {
                        cell,
                        radius: 2,
                        color: ColorToken::Good,
                        progress: Some(25),
                    },
                },
            },
            HudOp::Set {
                id: "b".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Badge {
                        unit,
                        icon: IconToken::Shield,
                        pips: Some(3),
                        color: ColorToken::Accent,
                    },
                },
            },
            HudOp::Set {
                id: "p".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Ping {
                        cell,
                        icon: IconToken::Alert,
                        remaining: 3,
                        color: ColorToken::Danger,
                    },
                },
            },
            HudOp::Set {
                id: "c".into(),
                record: RecordInput {
                    scope: Scope::House(A),
                    kind: RecordKindInput::Choice {
                        label: "Perk".into(),
                        remaining: 10,
                        options: vec![0, 1],
                    },
                },
            },
        ],
    )
    .unwrap();
    commit_batch(&mut w, staged);
    validate(&w).unwrap();

    // Timer at 0 is allowed on load; Ping at 0 is rejected.
    let mut zero_timer = w.clone();
    if let RecordKind::Timer { remaining, .. } = &mut zero_timer
        .mod_hud
        .as_mut()
        .unwrap()
        .records
        .get_mut(&Key {
            publisher: 0,
            id: "t".into(),
        })
        .unwrap()
        .kind
    {
        *remaining = 0;
    }
    validate(&zero_timer).unwrap();

    let mut zero_ping = w.clone();
    if let RecordKind::Ping { remaining, .. } = &mut zero_ping
        .mod_hud
        .as_mut()
        .unwrap()
        .records
        .get_mut(&Key {
            publisher: 0,
            id: "p".into(),
        })
        .unwrap()
        .kind
    {
        *remaining = 0;
    }
    assert!(validate(&zero_ping).is_err());

    // Tick 0 must be empty, last_offer_id == 0, active_mask == eligible_mask.
    let mut at_zero = w.clone();
    at_zero.tick = 0;
    assert!(validate(&at_zero).is_err());
    at_zero.mod_hud = Some(Box::new(State::new(0b0011, 0b0001)));
    validate(&at_zero).unwrap();
    at_zero.mod_hud.as_mut().unwrap().active_mask = 0b0001;
    assert!(validate(&at_zero).is_err());

    // Non-standard mode (Deathmatch) or inactive skirmish (sandbox) rejected.
    let mut dm = w.clone();
    dm.econ.settings.mode = Mode::Deathmatch(Vec::new());
    assert!(validate(&dm).is_err());
    let mut sandbox = w.clone();
    sandbox.econ.end.active = false;
    assert!(validate(&sandbox).is_err());

    // Dead/removed unit rejected.
    let mut dead_unit = w.clone();
    objects::remove(&mut dead_unit, unit);
    assert!(validate(&dead_unit).is_err());
    prune(&mut dead_unit);
    validate(&dead_unit).unwrap();

    // Unusable cell rejected.
    let mut bad_cell = w.clone();
    if let RecordKind::Ring { cell: c, .. } = &mut bad_cell
        .mod_hud
        .as_mut()
        .unwrap()
        .records
        .get_mut(&Key {
            publisher: 0,
            id: "r".into(),
        })
        .unwrap()
        .kind
    {
        *c = CellXY::new(0, 0);
    }
    assert!(validate(&bad_cell).is_err());

    // Defeated-locked house holding a choice is rejected.
    let mut locked = w.clone();
    locked.gameplay_ext_mut().defeated_locked.insert(A);
    assert!(validate(&locked).is_err());
    prune(&mut locked);
    validate(&locked).unwrap();

    // HUD-only world (no mod_actions): valid without choices and last_offer_id == 0,
    // rejected if last_offer_id > 0.
    let mut hud_only = hud_world(false);
    hud_only.mod_hud = Some(Box::new(State::new(0b0001, 0)));
    validate(&hud_only).unwrap();
    let s = stage_batch(
        &hud_only,
        0,
        &[HudOp::Set {
            id: "o".into(),
            record: RecordInput {
                scope: Scope::Public,
                kind: RecordKindInput::Objective(Objective {
                    label: "Survive".into(),
                    status: ObjectiveStatus::Active,
                }),
            },
        }],
    )
    .unwrap();
    commit_batch(&mut hud_only, s);
    validate(&hud_only).unwrap();
    hud_only.mod_hud.as_mut().unwrap().last_offer_id = 1;
    assert!(validate(&hud_only).is_err());
}

// nocite: design #631 mission HUD reservations, transmission aging, and restore checks
#[test]
fn mission_hud_reserved_rows_clear_fault_and_transmission_validation() {
    let mut w = hud_world(false);
    w.tick = 0; // Opening phase (`ticks_run == 0`)
    w.mod_hud = Some(Box::new(State::new(0b0001, 0)));

    let rules = MissionHudRules {
        publisher: 0,
        objective_ids: ["rescue", "extract"]
            .into_iter()
            .map(str::to_owned)
            .collect(),
        transmission_ids: ["rescue", "radio"].into_iter().map(str::to_owned).collect(),
    };
    assert_eq!(rules.reserved_rows(), 3);
    assert_eq!(rules.generic_screen_row_limit(), MAX_SCREEN_ROWS - 3);

    // Generic Set / Remove on reserved keys fault atomically.
    for reserved in ["rescue", "extract", crate::mission::COMMS_KEY] {
        assert_eq!(
            stage_batch_with_mission(
                &w,
                0,
                &[HudOp::Set {
                    id: reserved.into(),
                    record: RecordInput {
                        scope: Scope::Public,
                        kind: RecordKindInput::Timer {
                            label: "X".into(),
                            remaining: 10,
                            color: ColorToken::Neutral,
                        },
                    },
                }],
                Some(&rules),
            )
            .unwrap_err(),
            HudBatchError::ReservedKey
        );
        assert_eq!(
            stage_batch_with_mission(&w, 0, &[HudOp::Remove(reserved.into())], Some(&rules))
                .unwrap_err(),
            HudBatchError::ReservedKey
        );
    }

    // Generic ScreenRow capacity is enforced even before reserved keys are written.
    let mut fill_ops = Vec::new();
    for i in 0..rules.generic_screen_row_limit() {
        fill_ops.push(HudOp::Set {
            id: format!("g{i}"),
            record: RecordInput {
                scope: Scope::Public,
                kind: RecordKindInput::Timer {
                    label: format!("T{i}"),
                    remaining: 20,
                    color: ColorToken::Neutral,
                },
            },
        });
    }
    let staged = stage_batch_with_mission(&w, 0, &fill_ops, Some(&rules)).unwrap();
    commit_batch(&mut w, staged);

    // One more generic ScreenRow overflows even though reserved rows are still absent.
    assert_eq!(
        stage_batch_with_mission(
            &w,
            0,
            &[HudOp::Set {
                id: "overflow".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Timer {
                        label: "Over".into(),
                        remaining: 10,
                        color: ColorToken::Neutral,
                    },
                },
            }],
            Some(&rules),
        )
        .unwrap_err(),
        HudBatchError::CategoryLimitExceeded(Category::ScreenRow)
    );

    // Duplicate transmission in one batch faults atomically.
    assert_eq!(
        stage_batch_with_mission(
            &w,
            0,
            &[
                HudOp::MissionTransmit {
                    id: "radio".into(),
                    ticks: 5,
                },
                HudOp::MissionTransmit {
                    id: "rescue".into(),
                    ticks: 5,
                },
            ],
            Some(&rules),
        )
        .unwrap_err(),
        HudBatchError::DuplicateTransmission
    );

    // Opening-phase (`ticks_run == 0`) mission objectives + transmission all fit in reserved slots.
    let staged = stage_batch_with_mission(
        &w,
        0,
        &[
            HudOp::MissionObjective {
                id: "rescue".into(),
                status: ObjectiveStatus::Active,
            },
            HudOp::MissionObjective {
                id: "extract".into(),
                status: ObjectiveStatus::Complete,
            },
            HudOp::MissionTransmit {
                id: "rescue".into(), // Same ID as objective is allowed!
                ticks: 2,
            },
        ],
        Some(&rules),
    )
    .unwrap();
    commit_batch(&mut w, staged);

    // Simulate tick 1 completion (`opening = true`): transmission keeps full duration 2.
    w.tick = 1;
    end_tick(&mut w, true);
    let tx = transmission(&w, 0).unwrap();
    assert_eq!(tx.id, "rescue");
    assert_eq!(tx.posted_tick, 0);
    assert_eq!(tx.remaining, 2);
    validate(&w).unwrap();
    validate_mission_rules(&w, &rules).unwrap();

    // Generic Clear removes generic rows while preserving reserved mission rows.
    let cleared = stage_batch_with_mission(&w, 0, &[HudOp::Clear], Some(&rules)).unwrap();
    commit_batch(&mut w, cleared);
    assert_eq!(w.mod_hud.as_ref().unwrap().records.len(), 3);
    assert!(transmission(&w, 0).is_some());

    // Step 2 (`opening = false`): remaining decrements 2 -> 1.
    w.tick = 2;
    end_tick(&mut w, false);
    assert_eq!(transmission(&w, 0).unwrap().remaining, 1);
    validate(&w).unwrap();

    // Step 3 (`opening = false`): remaining 1 -> 0, pruned.
    w.tick = 3;
    end_tick(&mut w, false);
    assert!(transmission(&w, 0).is_none());

    // Post-tick transmission at completed tick 3 sets `posted_tick = 3`.
    let post = stage_batch_with_mission(
        &w,
        0,
        &[HudOp::MissionTransmit {
            id: "radio".into(),
            ticks: MAX_TICKS,
        }],
        Some(&rules),
    )
    .unwrap();
    commit_batch(&mut w, post);
    assert_eq!(transmission(&w, 0).unwrap().posted_tick, 3);
    validate(&w).unwrap();
    validate_mission_rules(&w, &rules).unwrap();

    // Forged lifetime (`remaining == MAX_TICKS` after elapsed == 1) fails validate().
    let mut bad_lifetime = w.clone();
    bad_lifetime.tick = 4;
    assert!(validate(&bad_lifetime).is_err());

    // Forged undeclared transmission ID fails validate_mission_rules().
    let mut bad_id = w.clone();
    if let RecordKind::Transmission(tx) = &mut bad_id
        .mod_hud
        .as_mut()
        .unwrap()
        .records
        .get_mut(&Key {
            publisher: 0,
            id: crate::mission::COMMS_KEY.into(),
        })
        .unwrap()
        .kind
    {
        tx.id = "forged".into();
    }
    validate(&bad_id).unwrap();
    assert!(validate_mission_rules(&bad_id, &rules).is_err());

    // Controller fault retires ALL records including reserved mission rows.
    fault_publisher(&mut w, 0);
    assert!(w.mod_hud.as_ref().unwrap().records.is_empty());
}
