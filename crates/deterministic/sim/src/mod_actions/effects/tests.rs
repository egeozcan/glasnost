//! Paid actions on synthetic types. Rejections must leave both the saved
//! world and the transient script counters and journal unchanged (#632).

use std::sync::Arc;

use glasnost_rules::mod_actions::{
    Action as Definition, ActionKind, Actor, ActorKind, Cost, ModActions, Relation, TargetKind,
};
use glasnost_rules::schema::Ruleset;
use glasnost_rules::sim::{BuildingType, Decimal, WarheadType, WeaponType};

use super::*;
use crate::combat::effects::Effect as Visual;
use crate::econ::{setup, shroud};
use crate::gameplay::{ApplyCtx, EventKind, Interests};
use crate::rules::Kind;
use crate::world::{Layer, Pos, Target};
use crate::{mod_actions, orders, save, testkit};

const OWNER: HouseId = HouseId(0); // nocite: synthetic issuer
const SIZE: i32 = 24; // nocite: synthetic map dimensions

fn cell() -> CellXY {
    testkit::mid(SIZE, 0, 0)
}

fn actor(kind: ActorKind, name: &str) -> Actor {
    Actor {
        kind,
        type_name: name.into(),
    }
}

// nocite: synthetic building and button parameters
fn rules(effect: Effect, target: TargetKind, relation: Option<Relation>) -> Ruleset {
    let mut r = testkit::ruleset();
    r.registries.insert("buildings".into(), vec!["POST".into()]);
    r.sim.buildings.insert(
        "POST".into(),
        BuildingType {
            strength: Some(170),
            foundation: Some([1, 1]),
            ..Default::default()
        },
    );
    let actors = if target == TargetKind::SelfActor {
        vec![actor(ActorKind::Vehicle, "BUGGY")]
    } else {
        Vec::new()
    };
    r.sim.general.mod_actions = Some(ModActions {
        xp_per_kill: None,
        resources: Vec::new(),
        actions: vec![Definition {
            id: "button".into(),
            label: "Button".into(),
            tooltip: None,
            icon: None,
            hotkey: None,
            choice_only: false,
            kind: ActionKind::Ability,
            actors,
            requires: Vec::new(),
            exclusive_group: None,
            cost: Some(Cost::Credits(13)),
            cooldown_ticks: 9,
            charges: Some(2),
            target,
            relation,
            range: None,
            effect,
        }],
    });
    r
}

fn interests() -> Interests {
    let mut interests = Interests::default();
    interests.add(EventKind::ModAction);
    interests
}

// nocite: synthetic seed, posts, balance and visible region
fn game(r: &Ruleset) -> World {
    let mut w = testkit::game_with(r, SIZE, 91);
    for (house, dx) in [(0, -6), (1, 6)] {
        testkit::spawn(
            &mut w,
            Kind::Building,
            "POST",
            house,
            testkit::mid(SIZE, dx, 0),
            0,
        );
    }
    setup::start_game(&mut w);
    // spec: S-0213 claim 1, S-0409 claim 17.
    w.tick = w.orders_blocked_through + 1;
    w.houses[0].credits = 100;
    shroud::area_reveal(&mut w, OWNER, Pos::centre(cell(), 0), 3);
    w.gameplay_events
        .get_or_insert_with(Default::default)
        .begin(interests());
    assert!(mod_actions::active_for(&w, OWNER));
    w
}

fn event_count(w: &World) -> u32 {
    w.gameplay_events.as_ref().unwrap().count(interests())
}

fn refused(w: &mut World, source: Option<ObjectId>, target: ModTarget) {
    let hash = save::state_hash(w);
    let next = w.next_id;
    let rng = w.rng.clone();
    let used = (w.scripted_creations, w.scripted_secondary_ops);
    let events = event_count(w);
    let effects = w.effects.len();
    let before = mod_actions::status(w, OWNER, 0, source);
    assert!(!mod_actions::apply(w, OWNER, 0, source, target));
    let after = mod_actions::status(w, OWNER, 0, source);
    assert_eq!(
        (after.balance, after.cooldown, after.charges),
        (before.balance, before.cooldown, before.charges)
    );
    assert_eq!(w.next_id, next);
    assert_eq!(w.rng, rng);
    assert_eq!((w.scripted_creations, w.scripted_secondary_ops), used);
    assert_eq!((event_count(w), w.effects.len()), (events, effects));
    assert_eq!(save::state_hash(w), hash);
}

// nocite: synthetic price, charges and cooldown after one use
fn committed(w: &mut World, source: Option<ObjectId>, target: ModTarget) {
    assert!(mod_actions::admit(w, OWNER, 0, source, target));
    assert!(mod_actions::apply(w, OWNER, 0, source, target));
    let status = mod_actions::status(w, OWNER, 0, source);
    assert_eq!(
        (w.houses[0].credits, status.cooldown, status.charges),
        (87, 9, Some(1))
    );
    assert_eq!(event_count(w), 1);
}

#[test]
fn full_health_is_free_and_both_repair_paths_clamp() {
    // spec: S-0302 Terms, S-0314 claim 9. Also exercise the gameplay
    // building path's noticed-health update and a self-bound repair.
    for own in [true, false] {
        let r = if own {
            rules(
                Effect::Heal { amount: i32::MAX },
                TargetKind::SelfActor,
                None,
            )
        } else {
            rules(
                Effect::Heal { amount: i32::MAX },
                TargetKind::Unit,
                Some(Relation::Ally),
            )
        };
        let mut w = game(&r);
        let id = if own {
            testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, cell(), 0)
        } else {
            w.houses[0].allies = vec![OWNER, HouseId(1)];
            testkit::spawn(&mut w, Kind::Building, "POST", 1, cell(), 0)
        };
        let source = own.then_some(id);
        let target = if own {
            ModTarget::SelfActor
        } else {
            ModTarget::Unit(id)
        };
        let hp = damage::strength(&w, id);
        assert!(!mod_actions::admit(&w, OWNER, 0, source, target));
        refused(&mut w, source, target);
        w.obj_mut(id).unwrap().health = hp - 5;
        committed(&mut w, source, target);
        let o = w.obj(id).unwrap();
        assert_eq!(o.health, hp);
        if !own {
            assert_eq!(o.econ.building.noticed_health, hp);
        }
    }
}

#[test]
fn reveal_reaches_shroud_at_both_supported_radii() {
    // spec: S-0409 claims 6 and 17, S1 row 6.
    for radius in [1, 10] {
        let mut w = game(&rules(Effect::Reveal { radius }, TargetKind::Cell, None));
        shroud::area_shroud(&mut w, OWNER, cell(), 10);
        assert!(!shroud::explored(&w, OWNER, cell()));
        let mut expected = w.clone();
        shroud::area_reveal(
            &mut expected,
            OWNER,
            Pos::centre(cell(), 0),
            i32::from(radius),
        );
        committed(&mut w, None, ModTarget::Cell(cell()));
        assert!(shroud::explored(&w, OWNER, cell()));
        for (c, _) in w.cells.grid.iter() {
            assert_eq!(
                shroud::explored(&w, OWNER, c),
                shroud::explored(&expected, OWNER, c)
            );
        }
    }
}

// nocite: synthetic weapon damage and uniform armour modifiers
fn weapon_game(unit: bool, disarm: bool) -> World {
    let mut r = rules(
        Effect::Weapon {
            name: "Pulse".into(),
        },
        if unit {
            TargetKind::Unit
        } else {
            TargetKind::Cell
        },
        unit.then_some(Relation::Enemy),
    );
    r.sim.warheads.insert(
        "Hit".into(),
        WarheadType {
            bomb_disarm: Some(disarm),
            verses: Some(vec![Decimal("1".into()); 11]),
            ..Default::default()
        },
    );
    r.sim.weapons.insert(
        "Pulse".into(),
        WeaponType {
            damage: Some(if disarm { 0 } else { 23 }),
            warhead: Some("Hit".into()),
            ..Default::default()
        },
    );
    game(&r)
}

#[test]
fn ordinary_weapon_refuses_guaranteed_misses_before_payment() {
    // spec: S-0303 claim 2. Simulate invalidation after admission. The
    // catalog also rejects static no-op definitions at load time.
    let target = ModTarget::Cell(cell());
    let original = weapon_game(false, false);
    assert!(mod_actions::admit(&original, OWNER, 0, None, target));
    for case in ["inert", "zero", "missing", "special"] {
        let mut w = original.clone();
        let combat = &mut Arc::make_mut(w.rules.as_mut().unwrap()).combat;
        match case {
            "inert" => w.map_flags.inert = true,
            "zero" => combat.weapons[0].damage = 0,
            "missing" => combat.weapons[0].warhead = None,
            _ => combat.warheads[0].temporal = true,
        }
        assert!(!mod_actions::admit(&w, OWNER, 0, None, target));
        refused(&mut w, None, target);
    }
    let mut w = original;
    committed(&mut w, None, target);
    assert!(
        w.effects.iter().any(
            |e| matches!(e, Visual::Detonation { pos, damage: 23, .. } if pos.cell() == cell())
        )
    );
}

#[test]
fn weapon_uses_live_target_and_disarm_requires_a_bomb_even_after_admission() {
    // spec: S-0303 claim 2, S-0519 claims 2, 3 and 7.
    for disarm in [false, true] {
        let mut w = weapon_game(true, disarm);
        let id = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, cell(), 0);
        let target = ModTarget::Unit(id);
        let hp = w.obj(id).unwrap().health;
        if disarm {
            w.map_flags.inert = true;
            let planter = testkit::spawn(
                &mut w,
                Kind::Infantry,
                "WALKER",
                0,
                testkit::mid(SIZE, 2, 0),
                0,
            );
            let carrier = Some(Target::Object(id));
            assert!(!mod_actions::admit(&w, OWNER, 0, None, target));
            refused(&mut w, None, target);
            bomb::plant(&mut w, Some(planter), carrier);
            assert!(mod_actions::admit(&w, OWNER, 0, None, target));
            bomb::disarm(&mut w, carrier);
            refused(&mut w, None, target);
            bomb::plant(&mut w, Some(planter), carrier);
        } else {
            w.obj_mut(id).unwrap().health = 1;
        }
        committed(&mut w, None, target);
        if disarm {
            assert!(!bomb::carries(&w, id));
            assert_eq!(w.obj(id).unwrap().health, hp);
        } else {
            // spec: S-0302 claim 14, S-0414 claim 21. A trigger has
            // no firing object but does credit its issuing house.
            assert!(gameplay::live_unit(&w, id).is_none());
            assert_eq!(crate::econ::stats::of(&w, OWNER).kills, 1);
        }
    }
}

fn reinforcement(kind: ActorKind, name: &str) -> Ruleset {
    rules(
        Effect::Spawn {
            unit: actor(kind, name),
        },
        TargetKind::Cell,
        None,
    )
}

// nocite: synthetic group size
fn group_game() -> World {
    // spec: S-0402 claim 19, S-0611 F5. One master and two off-map workers.
    let mut r = reinforcement(ActorKind::Vehicle, "CART");
    let group = &mut r.sim.vehicles.get_mut("CART").unwrap().econ;
    group.enslaves = Some("WALKER".into());
    group.slaves_number = Some(2);
    let w = game(&r);
    assert_eq!(objects::creation_set_size(&w, Kind::Vehicle, 0), 3);
    w
}

#[test]
fn reinforcement_matches_normal_play_time_placement_including_draws() {
    // spec: S-0202 claim 10, S-0208 claim 3, S-0216 claims 1–5.
    let target = ModTarget::Cell(cell());
    for (actor, kind, name) in [
        (ActorKind::Infantry, Kind::Infantry, "WALKER"),
        (ActorKind::Vehicle, Kind::Vehicle, "BUGGY"),
    ] {
        let mut w = game(&reinforcement(actor, name));
        let mut expected = w.clone();
        let rng = w.rng.clone();
        assert!(valid(&w, OWNER, 0, None, target));
        assert!(reserve(&mut w, 0));
        assert_eq!(w.rng, rng);
        execute(&mut w, OWNER, 0, None, target);
        assert!(testkit::spawn_in_play(&mut expected, kind, name, 0, cell(), 0, None).is_some());
        assert_eq!(w.rng, expected.rng);
        assert_eq!(save::state_hash(&w), save::state_hash(&expected));
        assert_eq!(w.scripted_creations, 1);
    }
}

#[test]
fn occupied_reserved_or_blocked_ground_never_attempts_placement() {
    // spec: S-0209 claims 1–5, S-0211 claim 10, S-0216 claims 2 and 5.
    let target = ModTarget::Cell(cell());
    let original = game(&reinforcement(ActorKind::Infantry, "WALKER"));
    assert!(mod_actions::admit(&original, OWNER, 0, None, target));
    let i = original.cells.idx(cell()).unwrap();
    for case in [
        "overlay", "deck", "bridge", "occupied", "incoming", "mark", "stale", "blocked",
    ] {
        let mut w = original.clone();
        match case {
            "overlay" => w.cells.grid.get_mut(cell()).unwrap().overlay = 1,
            "deck" => w.cells.deck[i] = true,
            "bridge" => w.cells.bridge_body[i] = true,
            "occupied" => {
                testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, cell(), 0);
            }
            "incoming" => w.cells.claim_vehicle(cell(), Layer::Ground, true),
            "mark" => w
                .cells
                .mark_infantry(cell(), Layer::Ground, 1, ObjectId(1), OWNER),
            "stale" => w.cells.occ[i][0].house = Some(HouseId(1)),
            _ => w.cells.grid.get_mut(cell()).unwrap().land = glasnost_map::terrain::land::ROCK,
        }
        assert!(!mod_actions::admit(&w, OWNER, 0, None, target), "{case}");
        refused(&mut w, None, target);
    }
}

#[test]
fn incoming_claim_after_issue_blocks_commit_without_revealing_it_in_preview() {
    // spec: S-0209 claim 1, S-0213 claims 1 and 3.
    let mut w = game(&reinforcement(ActorKind::Vehicle, "BUGGY"));
    let target = ModTarget::Cell(cell());
    assert!(orders::issue(
        &mut w,
        OWNER,
        mod_actions::order(0, None, target)
    ));
    w.cells.claim_vehicle(cell(), Layer::Ground, true);
    let mut control = w.clone();
    control.houses[0].pending.clear();
    assert!(mod_actions::preview(&control, OWNER, 0, None, target));
    orders::apply_pending(&mut w);
    assert_eq!(save::state_hash(&w), save::state_hash(&control));
    assert_eq!((event_count(&w), w.scripted_creations), (0, 0));
}

#[test]
fn descendant_ids_and_live_capacity_checked_before_reservation() {
    // spec: S-0611 F5. The root fits in both cases but its full set does not.
    let target = ModTarget::Cell(cell());
    let mut w = group_game();
    let next = w.next_id;
    w.next_id = u32::MAX - 3;
    assert!(!mod_actions::admit(&w, OWNER, 0, None, target));
    refused(&mut w, None, target);
    w.next_id = next;
    let capacity = gameplay::MAX_WORLD_OBJECTS - w.objects.len();
    w.gameplay_object_cap = Some(capacity - 2);
    assert!(!mod_actions::admit(&w, OWNER, 0, None, target));
    refused(&mut w, None, target);
    w.gameplay_object_cap = Some(capacity - 3);
    committed(&mut w, None, target);
    assert_eq!(w.next_id - next, 3);
    assert_eq!(w.scripted_creations, 3);
}

// nocite: synthetic placement for a script action
fn script_spawn(w: &mut World) -> Option<ObjectId> {
    let mut ctx = ApplyCtx::default();
    Action::SpawnUnit {
        seq: 1,
        kind: Kind::Infantry,
        type_index: 0,
        owner: OWNER,
        cell: testkit::mid(SIZE, 3, 0),
        facing: 0,
    }
    .apply(w, &mut ctx);
    ctx.resolve(TargetRef::Pending(1))
}

#[test]
fn scripted_and_ordered_creations_share_the_step_budget_without_refunds() {
    // spec: S-0203 claim 7, S-0213 claim 3, S-0611 F5.
    // nocite: design #630/#632. The step cap is independent of live count.
    let mut w = group_game();
    let target = ModTarget::Cell(cell());
    let next = w.next_id;
    w.scripted_creations = 4092;
    let id = script_spawn(&mut w).unwrap();
    Action::Despawn {
        target: TargetRef::Live(id),
        building: false,
    }
    .apply(&mut w, &mut ApplyCtx::default());
    assert_eq!(w.scripted_creations, 4093);
    let mut short = w.clone();
    assert!(short.gameplay_can_create(Kind::Infantry, 0));
    // Even many attempts one slot short consume no additional budget.
    for _ in 0..3 {
        assert!(mod_actions::admit(&short, OWNER, 0, None, target));
        refused(&mut short, None, target);
    }
    committed(&mut w, None, target);
    assert_eq!(w.next_id - next, 4);
    assert_eq!(w.scripted_creations, 4096);
    let rng = w.rng.clone();
    assert!(script_spawn(&mut w).is_none());
    assert_eq!(w.rng, rng);
    assert_eq!(w.next_id - next, 4);
    assert_eq!(w.scripted_creations, 4096);
}

#[test]
fn previous_step_exhaustion_does_not_prevent_issue_or_payment_next_step() {
    // spec: S-0203 claim 7, S-0213 claims 1 and 3.
    let mut w = group_game();
    w.scripted_creations = 4096;
    let target = ModTarget::Cell(cell());
    assert!(orders::issue(
        &mut w,
        OWNER,
        mod_actions::order(0, None, target)
    ));
    assert_eq!(w.scripted_creations, 4096);
    let mut restored = save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
    crate::tick::step(&mut w);
    crate::tick::step(&mut restored);
    assert_eq!(save::state_hash(&w), save::state_hash(&restored));
    assert_eq!(w.scripted_creations, 3);
    assert_eq!(w.houses[0].credits, 87);
    assert_eq!(event_count(&w), 1);
    assert_eq!(w.cells.list(cell(), Layer::Ground).len(), 1);
}
