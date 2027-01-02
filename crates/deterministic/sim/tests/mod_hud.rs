//! Integration tests for `#634` declarative mod HUD widgets, choice cards,
//! opening vs post-tick aging, simultaneous public claims, atomic commit/rollback,
//! and combined save/load extension sections.

mod econ_common;

use econ_common::*;
use glasnost_rules::mod_actions::{
    Action, ActionKind, Cost, Effect, ModActions, Resource, TargetKind,
};
use glasnost_rules::schema::Ruleset;
use glasnost_sim::gameplay::{ChoiceEvent, EventExtra, EventKind, Events, Interests};
use glasnost_sim::mod_actions::{
    self as actions, ModTarget, choice_status, order, resource, status,
};
use glasnost_sim::mod_hud::{
    self, ColorToken, HudOp, IconToken, Objective, ObjectiveStatus, RecordInput, RecordKind,
    RecordKindInput, Scope, State as HudState,
};
use glasnost_sim::orders;
use glasnost_sim::world::{HouseId, World};
use glasnost_sim::{save, tick};

const A: HouseId = HouseId(0);
const B: HouseId = HouseId(1);

fn choice_ability(id: &str, effect: Effect) -> Action {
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
        effect,
    }
}

fn choice_ruleset(actions: Vec<Action>) -> Ruleset {
    let mut r = ruleset();
    r.sim.general.mod_actions = Some(ModActions {
        xp_per_kill: Some(10),
        actions,
        resources: vec![Resource {
            id: "ore".into(),
            label: "Ore".into(),
            initial: 2,
            cap: 50,
            per_enemy_kill: 0,
        }],
    });
    r
}

fn arm_mod_action_events(w: &mut World) {
    let mut interests = Interests::default();
    interests.add(EventKind::ModAction);
    let mut journal = Box::<Events>::default();
    journal.begin(interests);
    w.gameplay_events = Some(journal);
}

fn start_world_at_zero(r: &Ruleset) -> World {
    let mut w = game(r);
    building(&mut w, "CONSTRUCTIONYARD", 0, -8, -4);
    building(&mut w, "CONSTRUCTIONYARD", 1, 8, 4);
    glasnost_sim::econ::setup::start_game(&mut w);
    set_credits(&mut w, 0, 5000);
    set_credits(&mut w, 1, 5000);
    w.mod_hud = Some(Box::new(HudState::new(0b0011, 0b0011)));
    w
}

fn start_world(r: &Ruleset) -> World {
    let mut w = start_world_at_zero(r);
    ready(&mut w);
    w
}

fn publish_choice(
    w: &mut World,
    publisher: u8,
    key: &str,
    scope: Scope,
    remaining: u32,
    options: Vec<u8>,
) -> u64 {
    let staged = mod_hud::stage_batch(
        w,
        publisher,
        &[HudOp::Set {
            id: key.into(),
            record: RecordInput {
                scope,
                kind: RecordKindInput::Choice {
                    label: "Choose Bonus".into(),
                    remaining,
                    options,
                },
            },
        }],
    )
    .unwrap();
    let offer_id = staged.last_offer_id();
    mod_hud::commit_batch(w, staged);
    offer_id
}

// nocite: design: #634 opening step skips aging; ticks=1 start entries are visible at boundary 1,
// clickable at boundary 1, and unselected entries expire/Done at boundary 2
#[test]
fn opening_tick_skips_aging_and_ticks_one_choice_works_at_boundary_one() {
    let r = choice_ruleset(vec![
        choice_ability(
            "grant_ore",
            Effect::Grant {
                id: "ore".into(),
                amount: 5,
            },
        ),
        choice_ability("custom_perk", Effect::Custom),
    ]);
    let mut w = start_world_at_zero(&r);
    // Clear initial order block so tick-0 refusal is tested specifically via ticks_run == 0,
    // and boundary-1 selection succeeds on tick 1.
    w.orders_blocked_through = -1;
    assert_eq!(tick::ticks_run(&w), 0);

    // Publish start timer, ping, and two ticks=1 choices before step 1 (opening tick).
    let cell = glasnost_sim::testkit::mid(32, 0, 0);
    let staged = mod_hud::stage_batch(
        &w,
        0,
        &[
            HudOp::Set {
                id: "t1".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Timer {
                        label: "Start timer".into(),
                        remaining: 1,
                        color: ColorToken::Accent,
                    },
                },
            },
            HudOp::Set {
                id: "p1".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Ping {
                        cell,
                        icon: IconToken::Alert,
                        remaining: 1,
                        color: ColorToken::Danger,
                    },
                },
            },
            HudOp::Set {
                id: "c_pick".into(),
                record: RecordInput {
                    scope: Scope::House(A),
                    kind: RecordKindInput::Choice {
                        label: "House A Pick".into(),
                        remaining: 1,
                        options: vec![0, 1],
                    },
                },
            },
            HudOp::Set {
                id: "c_drop".into(),
                record: RecordInput {
                    scope: Scope::House(B),
                    kind: RecordKindInput::Choice {
                        label: "House B Pick".into(),
                        remaining: 1,
                        options: vec![0, 1],
                    },
                },
            },
        ],
    )
    .unwrap();
    mod_hud::commit_batch(&mut w, staged);

    // At tick 0 (before first boundary), choice orders are refused!
    assert_eq!(choice_status(&w, A, 0, 1).reason, Some("Unavailable"));
    assert!(!orders::issue(
        &mut w,
        A,
        order(0, None, ModTarget::Choice { offer_id: 1 })
    ));

    // Step 1 (opening tick): no aging, so all ticks=1 entries arrive intact at boundary 1!
    arm_mod_action_events(&mut w);
    tick::step(&mut w);
    assert_eq!(tick::ticks_run(&w), 1);
    assert_eq!(mod_hud::find_choice(&w, 1).unwrap().2.remaining, 1);
    assert_eq!(mod_hud::find_choice(&w, 2).unwrap().2.remaining, 1);
    assert_eq!(mod_hud::records(&w).count(), 4);

    // At boundary 1, house A selects offer 1 (grant_ore), while house B leaves offer 2 unselected.
    assert_eq!(choice_status(&w, A, 0, 1).reason, None);
    assert!(actions::preview(
        &w,
        A,
        0,
        None,
        ModTarget::Choice { offer_id: 1 }
    ));
    assert!(orders::issue(
        &mut w,
        A,
        order(0, None, ModTarget::Choice { offer_id: 1 })
    ));
    // While pending, choice_status reports Pending.
    assert_eq!(choice_status(&w, A, 0, 1).reason, Some("Pending"));

    // Step 2: orders apply BEFORE end_tick aging -> house A gets +5 ore and event,
    // offer 2 and ping expire, timer reaches 0 (Done) and remains present!
    arm_mod_action_events(&mut w);
    tick::step(&mut w);
    assert_eq!(tick::ticks_run(&w), 2);
    assert_eq!(resource(&w, A, "ore"), Some(7));
    assert!(mod_hud::find_choice(&w, 1).is_none());
    assert!(mod_hud::find_choice(&w, 2).is_none());

    // Verify ChoiceEvent snapshot in ModAction event.
    let mut interests = Interests::default();
    interests.add(EventKind::ModAction);
    let events: Vec<_> = w
        .gameplay_events
        .as_ref()
        .unwrap()
        .matching(interests)
        .collect();
    assert_eq!(events.len(), 1);
    assert_eq!(
        events[0].extra,
        EventExtra::ModAction {
            action_id: 0,
            source: None,
            target: ModTarget::Choice { offer_id: 1 },
            target_cell: None,
            choice: Some(ChoiceEvent::new(0, "c_pick")),
        }
    );

    // Only the timer at remaining == 0 remains (ping & both choices gone).
    let remaining_records: Vec<_> = mod_hud::records(&w).collect();
    assert_eq!(remaining_records.len(), 1);
    assert_eq!(remaining_records[0].0.id, "t1");
    assert!(matches!(
        remaining_records[0].1.kind,
        RecordKind::Timer { remaining: 0, .. }
    ));
}

// nocite: design: #634 bidirectional choice_only isolation, simultaneous public claim,
// zero double debit, and atomic rollback when wants_mod_action is false
#[test]
fn choice_isolation_simultaneous_public_claim_and_rollback() {
    let mut paid_a = choice_ability(
        "paid_a",
        Effect::Grant {
            id: "ore".into(),
            amount: 10,
        },
    );
    paid_a.cost = Some(Cost::Credits(250));
    let mut paid_b = choice_ability("paid_b", Effect::Custom);
    paid_b.cost = Some(Cost::Credits(250));
    let mut ordinary = choice_ability("ordinary", Effect::Custom);
    ordinary.choice_only = false;

    let r = choice_ruleset(vec![paid_a, paid_b, ordinary]);
    let mut w = start_world(&r);
    tick::step(&mut w); // advance to tick 1

    let offer_id = publish_choice(&mut w, 0, "pub_pick", Scope::Public, 5, vec![0, 1]);

    // Bidirectional isolation:
    // 1. choice_only actions are Unavailable via ordinary status/preview/issue.
    assert_eq!(status(&w, A, 0, None).reason, Some("Unavailable"));
    assert!(!actions::preview(&w, A, 0, None, ModTarget::None));
    assert!(!orders::issue(&mut w, A, order(0, None, ModTarget::None)));
    // 2. Ordinary actions reject ModTarget::Choice.
    assert_eq!(
        choice_status(&w, A, 2, offer_id).reason,
        Some("Unavailable")
    );
    assert!(!actions::preview(
        &w,
        A,
        2,
        None,
        ModTarget::Choice { offer_id }
    ));
    assert!(!orders::issue(
        &mut w,
        A,
        order(2, None, ModTarget::Choice { offer_id })
    ));
    // 3. Choice actions reject non-None source or wrong offer_id.
    assert!(!orders::issue(
        &mut w,
        A,
        order(
            0,
            Some(glasnost_sim::world::ObjectId(1)),
            ModTarget::Choice { offer_id }
        )
    ));
    assert!(!orders::issue(
        &mut w,
        A,
        order(0, None, ModTarget::Choice { offer_id: 999 })
    ));

    // Rollback when wants_mod_action is false (even for native Grant effect!):
    let credits_before = w.houses[0].credits;
    assert!(orders::issue(
        &mut w,
        A,
        order(0, None, ModTarget::Choice { offer_id })
    ));
    w.gameplay_events = None; // no subscribed listener armed
    tick::step(&mut w);
    assert_eq!(w.houses[0].credits, credits_before);
    assert_eq!(resource(&w, A, "ore"), Some(2));
    assert_eq!(w.failed_mod_actions, vec![A]);
    // Card is still live (aged from 5 -> 4) because commit rolled back!
    assert_eq!(mod_hud::find_choice(&w, offer_id).unwrap().2.remaining, 4);

    // Simultaneous public claim by House A and House B in the same tick:
    let credits_a = w.houses[0].credits;
    let credits_b = w.houses[1].credits;
    assert!(orders::issue(
        &mut w,
        A,
        order(0, None, ModTarget::Choice { offer_id })
    ));
    assert!(orders::issue(
        &mut w,
        B,
        order(0, None, ModTarget::Choice { offer_id })
    ));
    arm_mod_action_events(&mut w);
    tick::step(&mut w);

    // House A wins in house order; House B is a clean no-op with zero debit!
    assert_eq!(w.houses[0].credits, credits_a - 250);
    assert_eq!(resource(&w, A, "ore"), Some(12));
    assert_eq!(w.houses[1].credits, credits_b);
    assert_eq!(resource(&w, B, "ore"), Some(2));
    assert_eq!(w.failed_mod_actions, vec![B]);
    assert!(mod_hud::find_choice(&w, offer_id).is_none());

    // Only ONE ModAction event was recorded.
    let mut interests = Interests::default();
    interests.add(EventKind::ModAction);
    assert_eq!(
        w.gameplay_events
            .as_ref()
            .unwrap()
            .matching(interests)
            .count(),
        1
    );
}

// nocite: design: #634 combined save extension bits (UPGRADE | MOD_ACTION | MOD_HUD | GAMEPLAY_EXT)
// and pending choice validation on restore (refuse tick-0 forged choice, accept live pending choice)
#[test]
fn combined_save_bits_and_pending_choice_validation_round_trip() {
    let r = choice_ruleset(vec![
        choice_ability(
            "bonus",
            Effect::Grant {
                id: "ore".into(),
                amount: 3,
            },
        ),
        choice_ability("custom", Effect::Custom),
    ]);
    let mut w = start_world(&r);
    w.activate_object_cap(); // activates GAMEPLAY_EXT_BIT
    tick::step(&mut w);

    let staged = mod_hud::stage_batch(
        &w,
        0,
        &[
            HudOp::Set {
                id: "obj".into(),
                record: RecordInput {
                    scope: Scope::Public,
                    kind: RecordKindInput::Objective(Objective {
                        label: "Secure".into(),
                        status: ObjectiveStatus::Active,
                    }),
                },
            },
            HudOp::Set {
                id: "pick".into(),
                record: RecordInput {
                    scope: Scope::House(A),
                    kind: RecordKindInput::Choice {
                        label: "Pick".into(),
                        remaining: 10,
                        options: vec![0, 1],
                    },
                },
            },
        ],
    )
    .unwrap();
    let offer_id = staged.last_offer_id();
    mod_hud::commit_batch(&mut w, staged);

    // Queue a live pending choice order for house A.
    assert!(orders::issue(
        &mut w,
        A,
        order(0, None, ModTarget::Choice { offer_id })
    ));

    // Verify all four extension bits are set and round-trip cleanly with identical hash.
    let version = save::format_version(&w);
    assert_eq!(
        version,
        save::FORMAT_VERSION | (1 << 31) | (1 << 30) | (1 << 29) | (1 << 28)
    );
    let bytes = save::save(&w);
    let restored = save::load(&bytes, w.rules_arc(), glasnost_sim::testkit::catalogue()).unwrap();
    assert_eq!(save::save(&restored), bytes);
    assert_eq!(save::state_hash(&restored), save::state_hash(&w));

    // Tampering with MOD_HUD_BIT alone fails closed.
    let (ver, tail) = postcard::take_from_bytes::<u32>(&bytes).unwrap();
    let mut stripped = postcard::to_allocvec(&(ver ^ (1 << 28))).unwrap();
    stripped.extend_from_slice(tail);
    assert!(save::load(&stripped, w.rules_arc(), glasnost_sim::testkit::catalogue()).is_err());

    // Forged pending choice at tick 0 is rejected by save::load.
    let mut tick_zero = start_world_at_zero(&r);
    assert_eq!(tick::ticks_run(&tick_zero), 0);
    tick_zero.houses[0]
        .pending
        .push(order(0, None, ModTarget::Choice { offer_id: 1 }));
    let forged = save::save(&tick_zero);
    assert!(save::load(&forged, w.rules_arc(), glasnost_sim::testkit::catalogue()).is_err());

    // Forged pending choice with future/missing offer_id at tick 1 is rejected.
    let mut bad_offer = restored.clone();
    bad_offer.houses[0].pending.clear();
    bad_offer.houses[0]
        .pending
        .push(order(0, None, ModTarget::Choice { offer_id: 99 }));
    assert!(
        save::load(
            &save::save(&bad_offer),
            w.rules_arc(),
            glasnost_sim::testkit::catalogue()
        )
        .is_err()
    );

    // Executing the restored world completes the pending choice identically to the original!
    let mut live_a = w;
    let mut live_b = restored;
    arm_mod_action_events(&mut live_a);
    arm_mod_action_events(&mut live_b);
    tick::step(&mut live_a);
    tick::step(&mut live_b);
    assert_eq!(resource(&live_a, A, "ore"), Some(5));
    assert_eq!(save::state_hash(&live_a), save::state_hash(&live_b));
}
