//! Synthetic skirmishes for mod-defined actions (#632).

mod econ_common;

use econ_common::*;
use glasnost_map::CellXY;
use glasnost_rules::mod_actions::{
    Action, ActionKind, Actor, ActorKind, Cost, Effect, ModActions, Relation, Resource, TargetKind,
};
use glasnost_rules::schema::Ruleset;
use glasnost_sim::cloak::{CloakState, Disguise, DisguiseAs};
use glasnost_sim::combat::damage::{self, Hit};
use glasnost_sim::econ::{harvest, power, production, setup, shroud};
use glasnost_sim::gameplay::{EventKind, Interests};
use glasnost_sim::mod_actions::{self as actions, ModTarget, order, resource, status};
use glasnost_sim::orders::{self, Order};
use glasnost_sim::rules::{Behaviour, Kind, SimRules};
use glasnost_sim::upgrades::{self, UpgradeOffer, Upgrades};
use glasnost_sim::world::{HouseId, ObjectId, Pos, World};
use glasnost_sim::{mind, objects, save, strike, testkit};

const A: HouseId = HouseId(0);
const B: HouseId = HouseId(1);

fn actor(kind: ActorKind, name: &str) -> Actor {
    Actor {
        kind,
        type_name: name.into(),
    }
}

fn ability(name: &str, effect: Effect) -> Action {
    Action {
        id: name.into(),
        label: name.into(),
        tooltip: None,
        icon: None,
        hotkey: None,
        choice_only: false,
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

fn doctrine(name: &str, effect: Effect) -> Action {
    Action {
        kind: ActionKind::Doctrine,
        ..ability(name, effect)
    }
}

fn grant(amount: u32) -> Effect {
    Effect::Grant {
        id: "ore".into(),
        amount,
    }
}

fn configured(actions: Vec<Action>) -> Ruleset {
    let mut r = ruleset();
    r.sim.general.mod_actions = Some(ModActions {
        xp_per_kill: Some(11),
        actions,
        resources: vec![Resource {
            id: "ore".into(),
            label: "Ore".into(),
            initial: 2,
            cap: 19,
            per_enemy_kill: 3,
        }],
    });
    r
}

fn start(r: &Ruleset) -> World {
    let mut w = game(r);
    building(&mut w, "CONSTRUCTIONYARD", 0, -8, -4);
    building(&mut w, "WARWORKS", 0, -4, -4);
    building(&mut w, "HUT", 1, 8, 4);
    setup::start_game(&mut w);
    ready(&mut w);
    set_credits(&mut w, 0, 10000);
    w
}

fn tank(w: &mut World, house: HouseId, x: i32, y: i32) -> ObjectId {
    testkit::spawn(
        w,
        Kind::Vehicle,
        "TANK",
        house.0,
        testkit::mid(SIZE, x, y),
        0,
    )
}

fn global(id: u8) -> Order {
    order(id, None, ModTarget::None)
}

fn buy(w: &mut World, id: u8) {
    assert!(issue(w, 0, global(id)));
    step(w);
}

fn reload(w: &World) -> World {
    let copy = save::load(&save::save(w), w.rules_arc(), testkit::catalogue()).unwrap();
    assert_eq!(save::state_hash(w), save::state_hash(&copy));
    copy
}

fn listen(w: &mut World) -> Interests {
    let mut interests = Interests::default();
    interests.add(EventKind::ModAction);
    w.gameplay_events
        .get_or_insert_with(Default::default)
        .begin(interests);
    interests
}

// spec: S-0213 claims 1–3, S-0404 claim 4. Design #632: ordered graph,
// purchase currency, lifetime use and pending order persistence.
#[test]
fn branches_costs_and_pending_saves_are_authoritative() {
    let mut base = doctrine("base", grant(5));
    base.cost = Some(Cost::Credits(61));
    let mut left = doctrine("left", grant(2));
    left.requires.push("base".into());
    left.exclusive_group = Some("branch".into());
    left.cost = Some(Cost::Resource {
        id: "ore".into(),
        amount: 7,
    });
    let right = Action {
        id: "right".into(),
        ..left.clone()
    };
    let mut top = doctrine("top", grant(30));
    top.requires.push("left".into());
    let mut recycle = ability("recycle", grant(2));
    recycle.cost = Some(Cost::Resource {
        id: "ore".into(),
        amount: 5,
    });
    let mut w = start(&configured(vec![
        base,
        left,
        right,
        top,
        recycle,
        ability("extra", grant(4)),
    ]));
    assert!(upgrades::rules(&w).is_none());
    assert!(!upgrades::active_for(&w, A));
    assert_eq!(actions::lookup(&w, "left"), Some(1));
    assert_eq!(actions::lookup(&w, "missing"), None);
    assert_eq!(status(&w, A, 0, None).balance, 10000);
    assert_eq!(status(&w, A, 1, None).balance, 2);
    for id in [1, 3, 4, u8::MAX] {
        assert!(!issue(&mut w, 0, global(id)));
    }
    assert!(!issue(&mut w, 255, global(0)));
    assert!(issue(&mut w, 0, global(0)));
    assert!(!issue(&mut w, 0, global(5)));
    let mut copy = reload(&w);
    let mut bad = w.clone();
    force(&mut bad, 0, global(5));
    assert!(save::load(&save::save(&bad), w.rules_arc(), testkit::catalogue()).is_err());
    for w in [&mut w, &mut copy] {
        step(w);
        assert!(status(w, A, 0, None).owned);
        assert!(!status(w, B, 0, None).owned);
        assert_eq!(credits(w, 0), 9939);
        assert_eq!(resource(w, A, "ore"), Some(7));
        assert!(!issue(w, 0, global(0)));
        buy(w, 1);
        assert_eq!(resource(w, A, "ore"), Some(2));
        buy(w, 3);
        assert!(!issue(w, 0, global(2)));
        assert_eq!(resource(w, A, "ore"), Some(19));
        assert!(!issue(w, 0, global(5)));
        buy(w, 4);
        assert_eq!(resource(w, A, "ore"), Some(16));
        assert_eq!(resource(w, B, "ore"), Some(2));
    }
    assert_eq!(save::state_hash(&w), save::state_hash(&copy));
    reload(&w);
}

// spec: S-0414 claim 22, S-0213 claim 3, S-0404 claims 2 and 6.
#[test]
fn legacy_and_mod_purchases_share_one_kill_credit_and_one_balance() {
    let mut deal = doctrine(
        "deal",
        Effect::Discount {
            types: vec![actor(ActorKind::Vehicle, "TANK")],
            kind: None,
            percent: 35,
        },
    );
    deal.cost = Some(Cost::Xp(11));
    let mut r = configured(vec![deal]);
    r.sim.general.upgrades = Some(Upgrades {
        tanks: vec!["TANK".into()],
        xp_per_kill: 11,
        offers: vec![UpgradeOffer {
            effect: upgrades::Effect::TankDiscount,
            cost: 11,
            percent: 23,
        }],
    });
    let mut w = start(&r);
    let earn = |w: &mut World| {
        let v = tank(w, B, 3, 5);
        for _ in 0..2 {
            damage::apply(
                w,
                v,
                Hit {
                    amount: 10000,
                    warhead: None,
                    distance: 0,
                    attacker: None,
                    house: Some(A),
                    ignore_defences: true,
                    no_escape: true,
                },
            );
        }
    };
    earn(&mut w);
    assert_eq!(resource(&w, A, "ore"), Some(5));
    assert_eq!(status(&w, A, 0, None).balance, 11);
    let ty = t(&w, Kind::Vehicle, "TANK");
    assert!(issue(&mut w, 0, Order::Build { what: ty }));
    assert!(issue(
        &mut w,
        0,
        Order::BuyUpgrade(upgrades::Effect::TankDiscount)
    ));
    assert!(issue(&mut w, 0, global(0)));
    step(&mut w);
    assert!(!status(&w, A, 0, None).owned);
    assert_eq!(status(&w, A, 0, None).balance, 0);
    assert_eq!(production::price(&w, A, ty), 770);
    earn(&mut w);
    buy(&mut w, 0);
    assert_eq!(production::price(&w, A, ty), 500);
    assert_eq!(production::price(&w, B, ty), 1000);
    assert_eq!(item(&w, 0, ty).unwrap().start_price, 1000);
    testkit::run(&mut w, 50);
    assert!(credits(&w, 0) < 10000);
    assert!(issue(&mut w, 0, Order::Cancel { what: ty }));
    step(&mut w);
    assert_eq!(credits(&w, 0), 10000);
    reload(&w);
}

fn timed() -> Action {
    let mut a = ability("pulse", grant(1));
    a.actors.push(actor(ActorKind::Vehicle, "TANK"));
    a.charges = Some(2);
    a.cooldown_ticks = 3;
    a.cost = Some(Cost::Credits(7));
    a
}

// spec: S-0203 claim 7, S-0213 claim 3, S-0519 claim 19.
// A refused action must not run even the ordinary post-order strike sweep.
#[test]
fn rejected_stale_order_matches_an_otherwise_identical_tick() {
    let mut control = start(&configured(vec![timed()]));
    let unit = tank(&mut control, A, 1, 2);
    let interests = listen(&mut control);
    let mut stale = control.clone();
    assert!(issue(&mut stale, 0, order(0, Some(unit), ModTarget::None)));
    for w in [&mut control, &mut stale] {
        mind::set_owner(w, unit, Some(B));
    }
    // A changed target epoch at this exact boundary makes an extra
    // sweep observable, before the next turn pass can synchronize it.
    let mut boundary = stale.clone();
    boundary.strike.strikes.insert(
        unit,
        strike::Strike {
            watched_epoch: 17,
            active: true,
            target: Some(unit),
            ..Default::default()
        },
    );
    orders::apply_pending(&mut boundary);
    assert!(boundary.strike.strikes[&unit].active);
    strike::sweep(&mut boundary);
    assert!(!boundary.strike.strikes[&unit].active);
    step(&mut control);
    step(&mut stale);
    assert_eq!(save::state_hash(&control), save::state_hash(&stale));
    assert_eq!(stale.gameplay_events.as_ref().unwrap().count(interests), 0);
    assert_eq!(credits(&stale, 0), 10000);
    assert_eq!(status(&stale, B, 0, Some(unit)).charges, Some(2));
}

// spec: S-0213 claims 1 and 3, S-0414 claim 11, S-0405 claim 20.
#[test]
fn scope_and_activity_are_checked_at_issue_and_application() {
    let r = configured(vec![timed(), ability("house", grant(1))]);
    let mut sandbox = game(&r);
    ready(&mut sandbox);
    assert!(actions::definitions(&sandbox).is_none());
    assert!(!issue(&mut sandbox, 0, global(1)));
    sandbox.econ.settings.mode = glasnost_sim::deathmatch::Mode::AllBaseUnits;
    setup::start_game(&mut sandbox);
    assert!(actions::definitions(&sandbox).is_none());
    let mut w = start(&r);
    let unit = tank(&mut w, A, 1, 1);
    let other = building(&mut w, "HUT", 0, 3, 3);
    let fire = order(0, Some(unit), ModTarget::None);
    let before = save::state_hash(&w);
    assert!(!issue(&mut w, 1, fire.clone()));
    for o in [
        global(0),
        order(0, Some(other), ModTarget::None),
        order(0, Some(ObjectId(u32::MAX)), ModTarget::None),
        order(0, Some(unit), ModTarget::SelfActor),
        order(1, Some(unit), ModTarget::None),
    ] {
        assert!(!issue(&mut w, 0, o));
    }
    assert_eq!(save::state_hash(&w), before);
    power::apply_disabled(&mut w, unit, true);
    assert!(actions::matches_source(&w, A, 0, Some(unit)));
    assert!(!issue(&mut w, 0, fire.clone()));
    power::apply_disabled(&mut w, unit, false);
    assert!(issue(&mut w, 0, fire.clone()));
    set_credits(&mut w, 0, 6);
    orders::apply_pending(&mut w);
    assert_eq!(credits(&w, 0), 6);
    set_credits(&mut w, 0, 7);
    assert!(issue(&mut w, 0, Order::Surrender));
    assert!(issue(&mut w, 0, fire));
    orders::apply_pending(&mut w);
    assert!(!actions::active_for(&w, A));
    assert_eq!(credits(&w, 0), 7);
    assert_eq!(resource(&w, A, "ore"), Some(2));
}

// spec: S-0203 claim 1, S-0601 claim 6. Design #632: object lifetime.
#[test]
fn charges_and_cooldowns_survive_capture_limbo_and_reload() {
    let mut w = start(&configured(vec![timed()]));
    let first = tank(&mut w, A, 2, 1);
    let second = tank(&mut w, A, 3, 1);
    let fire = order(0, Some(first), ModTarget::None);
    assert!(issue(&mut w, 0, fire.clone()));
    step(&mut w);
    let s = status(&w, A, 0, Some(first));
    assert_eq!((s.charges, s.cooldown), (Some(1), 2));
    assert!(!issue(&mut w, 0, fire.clone()));
    assert_eq!(status(&w, A, 0, Some(second)).charges, Some(2));
    assert_eq!(status(&w, A, 0, Some(second)).cooldown, 0);
    let pos = w.obj(first).unwrap().pos;
    objects::take_inside(&mut w, first);
    actions::maintain(&mut w);
    assert!(!issue(&mut w, 0, fire.clone()));
    w = reload(&w);
    objects::place(&mut w, first, pos, 0);
    mind::set_owner(&mut w, first, Some(B));
    set_credits(&mut w, 1, 25);
    step(&mut w);
    assert_eq!(status(&w, B, 0, Some(first)).cooldown, 1);
    assert!(!issue(&mut w, 1, fire.clone()));
    step(&mut w);
    assert!(issue(&mut w, 1, fire.clone()));
    step(&mut w);
    assert_eq!(credits(&w, 1), 18);
    testkit::run(&mut w, 3);
    assert_eq!(status(&w, B, 0, Some(first)).charges, Some(0));
    assert!(!issue(&mut w, 1, fire));
    objects::remove(&mut w, first);
    actions::maintain(&mut w);
    reload(&w);
}

// spec: S-0516 claims 35, 37, 40. S-0213 claims 1 and 3.
#[test]
fn preview_uses_the_shown_house_but_orders_recheck_disguises() {
    let mut mend = ability("mend", Effect::Heal { amount: 1 });
    mend.target = TargetKind::Unit;
    mend.relation = Some(Relation::Ally);
    let mut tag = ability("tag", Effect::Custom);
    tag.target = TargetKind::Unit;
    tag.relation = Some(Relation::Enemy);
    tag.charges = Some(1);
    let mut r = configured(vec![mend, tag]);
    r.sim.general.economy.shroud = Some(false);
    let ally = HouseId(2);
    let mut setup = testkit::setup(7);
    let mut third = setup.houses[1].clone();
    third.name = "Gamma".into();
    setup.houses.push(third);
    setup.alliances.push((A.0, ally.0));
    let mut w = glasnost_sim::load::new_game(
        std::sync::Arc::new(SimRules::new(&r, "synthetic-test")),
        &testkit::empty_map(SIZE),
        testkit::catalogue(),
        &setup,
    )
    .unwrap();
    setup::start_game(&mut w);
    w.tick = w.orders_blocked_through + 1;
    let real = tank(&mut w, ally, 1, 1);
    let fake = tank(&mut w, B, 2, 1);
    for id in [real, fake] {
        w.obj_mut(id).unwrap().health -= 1;
    }
    let disguise = Disguise {
        what: Some(DisguiseAs::Vehicle(w.obj(real).unwrap().type_index)),
        house: Some(ally),
        since: w.tick,
    };
    w.obj_mut(fake).unwrap().cloak.disguise = Some(disguise);
    let preview = |w: &World, action, id| actions::preview(w, A, action, None, ModTarget::Unit(id));
    let pick = |action, id| order(action, None, ModTarget::Unit(id));
    for id in [real, fake] {
        assert!(preview(&w, 0, id));
        assert!(!preview(&w, 1, id));
    }
    assert!(!issue(&mut w, 0, pick(0, fake)));
    assert!(!issue(&mut w, 0, pick(1, fake)));
    assert!(issue(&mut w, 0, pick(0, real)));
    orders::apply_pending(&mut w);
    assert_eq!(w.obj(real).unwrap().health, damage::strength(&w, real));

    let interests = listen(&mut w);
    let cell = w.obj(fake).unwrap().pos.cell();
    w.cloak.detectors.insert((A.0, cell), 1);
    assert!(!preview(&w, 0, fake));
    assert!(preview(&w, 1, fake));
    assert!(issue(&mut w, 0, pick(1, fake)));
    w.cloak.detectors.remove(&(A.0, cell));
    orders::apply_pending(&mut w);
    assert_eq!(status(&w, A, 1, None).charges, Some(1));
    assert_eq!(w.gameplay_events.as_ref().unwrap().count(interests), 0);

    // A disguise without a house must not fall back to the real enemy owner.
    w.obj_mut(fake).unwrap().cloak.disguise = Some(Disguise {
        house: None,
        ..disguise
    });
    assert!(!preview(&w, 0, fake));
    assert!(!preview(&w, 1, fake));
}

// spec: S-0302 Terms. Design #632: only a damaged actor can self-repair.
#[test]
fn self_repair_readiness_tracks_unit_and_building_health() {
    let mut repair = ability("repair", Effect::Heal { amount: 4 });
    repair.target = TargetKind::SelfActor;
    repair.actors = vec![
        actor(ActorKind::Vehicle, "TANK"),
        actor(ActorKind::Building, "BARRACKS"),
    ];
    let mut w = start(&configured(vec![repair]));
    let unit = tank(&mut w, A, 1, 1);
    let building = building(&mut w, "BARRACKS", 0, 3, 3);
    for id in [unit, building] {
        let source = Some(id);
        let repair = order(0, source, ModTarget::SelfActor);
        let full = damage::strength(&w, id);
        assert_eq!(status(&w, A, 0, source).reason, Some("Full health"));
        assert!(!actions::preview(&w, A, 0, source, ModTarget::SelfActor));
        assert!(!issue(&mut w, 0, repair.clone()));
        w.obj_mut(id).unwrap().health = full - 1;
        assert_eq!(status(&w, A, 0, source).reason, None);
        assert!(actions::preview(&w, A, 0, source, ModTarget::SelfActor));
        assert!(issue(&mut w, 0, repair));
        orders::apply_pending(&mut w);
        assert_eq!(w.obj(id).unwrap().health, full);
        assert_eq!(status(&w, A, 0, source).reason, Some("Full health"));
    }
}

// spec: S-0409 claims 3, 11, 17. S-0516 claims 26, 35, 40.
// A detected disguise is targetable. A hostile gap can revoke the target
// after admission even when the seen bit is still set.
#[test]
fn targets_require_current_exploration_and_viewer_visibility() {
    let mut tag = ability("tag", Effect::Custom);
    tag.target = TargetKind::Unit;
    tag.relation = Some(Relation::Enemy);
    tag.cost = Some(Cost::Credits(80));
    tag.charges = Some(1);
    tag.actors.push(actor(ActorKind::Vehicle, "TANK"));
    tag.range = Some(5);
    let mut ally = tag.clone();
    ally.id = "ally".into();
    ally.relation = Some(Relation::Ally);
    let mut r = configured(vec![tag, ally]);
    r.sim.general.economy.shroud = Some(false);
    let gap = r.sim.buildings.get_mut("TOWER").unwrap();
    gap.gap_generator = Some(true);
    gap.econ.gap_radius_in_cells = Some(3);
    let mut w = start(&r);
    let interests = listen(&mut w);
    let first = tank(&mut w, A, 0, 0);
    let target = tank(&mut w, B, 3, 4);
    let far = tank(&mut w, B, 4, 4);
    let cell = w.obj(target).unwrap().pos.cell();
    let pick = |action, id| order(action, Some(first), ModTarget::Unit(id));
    assert!(shroud::explored(&w, A, cell));
    assert!(!shroud::seen(&w, A, cell));
    assert!(!issue(&mut w, 0, pick(0, first)));
    assert!(!issue(&mut w, 0, pick(1, first)));
    assert!(!issue(&mut w, 0, pick(0, far)));
    assert!(!issue(&mut w, 0, pick(0, ObjectId(u32::MAX))));
    assert!(issue(&mut w, 0, pick(0, target)));
    w.houses[0].allies = vec![A, B];
    orders::apply_pending(&mut w);
    assert!(!issue(&mut w, 0, pick(0, target)));
    assert!(issue(&mut w, 0, pick(1, target)));
    w.houses[0].allies = vec![A];
    orders::apply_pending(&mut w);

    w.obj_mut(target).unwrap().cloak.state = CloakState::Cloaked;
    assert!(!issue(&mut w, 0, pick(0, target)));
    w.cloak.sensors.insert((A.0, cell), 1);
    w.obj_mut(target).unwrap().cloak.disguise = Some(Disguise {
        what: Some(DisguiseAs::Vehicle(0)),
        house: Some(A),
        since: 0,
    });
    assert!(!issue(&mut w, 0, pick(0, target)));
    w.cloak.detectors.insert((A.0, cell), 1);
    assert!(issue(&mut w, 0, pick(0, target)));
    shroud::area_reveal(&mut w, A, Pos::centre(cell, 0), 2);
    let gap = building(&mut w, "TOWER", 1, 3, 5);
    shroud::gap_refresh(&mut w, gap);
    assert!(shroud::seen(&w, A, cell));
    assert!(!shroud::explored(&w, A, cell));
    orders::apply_pending(&mut w);
    assert!(!issue(&mut w, 0, pick(0, target)));
    assert_eq!(credits(&w, 0), 10000);
    assert_eq!(w.gameplay_events.as_ref().unwrap().count(interests), 0);
    shroud::area_reveal(&mut w, A, Pos::centre(cell, 0), 2);
    assert!(issue(&mut w, 0, pick(0, target)));
    orders::apply_pending(&mut w);
    assert_eq!(credits(&w, 0), 9920);
    assert_eq!(w.gameplay_events.as_ref().unwrap().count(interests), 1);
    assert_eq!(status(&w, A, 0, Some(first)).charges, Some(0));
}

// spec: S-0405 claim 8, S-0409 claims 3, 17. Design #632: ranges
// measured from the top left of an operational building.
#[test]
fn building_orders_use_the_anchor_and_recheck_operation() {
    let mut a = ability("scan", Effect::Reveal { radius: 1 });
    a.actors.push(actor(ActorKind::Building, "BARRACKS"));
    a.range = Some(3);
    a.target = TargetKind::Cell;
    a.cost = Some(Cost::Credits(20));
    let mut w = start(&configured(vec![a]));
    let b = building(&mut w, "BARRACKS", 0, 0, 0);
    let scan = |c| order(0, Some(b), ModTarget::Cell(c));
    let cell = testkit::mid(SIZE, 3, 0);
    assert!(!shroud::explored(&w, A, cell));
    assert!(!issue(&mut w, 0, scan(CellXY::new(i32::MIN, i32::MAX))));
    assert!(!issue(&mut w, 0, scan(testkit::mid(SIZE, 4, 0))));
    assert!(issue(&mut w, 0, scan(cell)));
    w.obj_mut(b).unwrap().beh.queued = Some(Behaviour::Selling);
    orders::apply_pending(&mut w);
    assert_eq!(credits(&w, 0), 10000);
    w.obj_mut(b).unwrap().beh.queued = Some(Behaviour::Construction);
    assert!(!issue(&mut w, 0, scan(cell)));
    w.obj_mut(b).unwrap().beh.queued = None;
    w.obj_mut(b).unwrap().econ.building.switched_off = true;
    assert!(!issue(&mut w, 0, scan(cell)));
    w.obj_mut(b).unwrap().econ.building.switched_off = false;
    assert!(issue(&mut w, 0, scan(cell)));
    orders::apply_pending(&mut w);
    assert_eq!(credits(&w, 0), 9980);
    assert!(shroud::explored(&w, A, cell));
}

// spec: S-0302 F1 and F8. Design #632: round once after summing doctrines.
#[test]
fn shot_damage_and_estimates_share_the_capped_positive_bonus() {
    let bonus = |name, percent| {
        doctrine(
            name,
            Effect::Firepower {
                types: vec![actor(ActorKind::Vehicle, "CART")],
                percent,
            },
        )
    };
    let mut r = configured(vec![bonus("a", 26), bonus("b", 26)]);
    let combat = testkit::combat_ruleset().sim;
    r.sim.weapons = combat.weapons;
    r.sim.warheads = combat.warheads;
    r.sim.projectiles = combat.projectiles;
    r.sim.weapons.get_mut("Rifle").unwrap().damage = Some(-31);
    r.sim.weapons.get_mut("Cannon").unwrap().damage = Some(i32::MAX);
    r.sim.warheads.get_mut("HE").unwrap().verses = Some(vec![dec("1").unwrap(); 11]);
    let mut w = start(&r);
    buy(&mut w, 0);
    buy(&mut w, 1);
    let gun = w.rules().combat.weapon_index["Gun"];
    let heal = w.rules().combat.weapon_index["Rifle"];
    let high = w.rules().combat.weapon_index["Cannon"];
    let firer = testkit::spawn(
        &mut w,
        Kind::Vehicle,
        "CART",
        0,
        testkit::mid(SIZE, 0, 0),
        0,
    );
    let target = tank(&mut w, B, 1, 2);
    assert_eq!(damage::shot_e1(&w, target, gun), 30);
    assert_eq!(damage::shot_e1(&w, firer, gun), 45);
    assert_eq!(damage::shot_damage(&w, firer, gun), 45);
    assert_eq!(damage::expected_damage(&w, firer, gun, target), 45);
    assert_eq!(damage::shot_e1(&w, firer, heal), -31);
    assert_eq!(damage::shot_e1(&w, firer, high), i32::MAX);
}

fn kind_discount(id: &str, kind: ActorKind) -> Action {
    doctrine(
        id,
        Effect::Discount {
            types: vec![],
            kind: Some(kind),
            percent: 50,
        },
    )
}

// spec: S-0402 claim 18, S-0404 claims 2 and 6, S-0408 F2.
#[test]
fn a_bundle_keeps_its_price_grant_threshold_and_full_failure_refund() {
    let mut r = configured(vec![
        kind_discount("building", ActorKind::Building),
        kind_discount("unit", ActorKind::Vehicle),
    ]);
    r.sim.buildings.get_mut("TOWER").unwrap().econ.free_unit = Some("JEEP".into());
    r.sim.vehicles.get_mut("JEEP").unwrap().cost = Some(800);
    let mut w = start(&r);
    let ty = t(&w, Kind::Building, "TOWER");
    assert!(issue(&mut w, 0, Order::Build { what: ty }));
    step(&mut w);
    buy(&mut w, 0);
    buy(&mut w, 1);
    assert_eq!(production::price(&w, A, ty), 1000);
    assert_eq!(production::price(&w, A, t(&w, Kind::Building, "HUT")), 500);
    assert_eq!(production::price(&w, A, t(&w, Kind::Vehicle, "JEEP")), 400);
    assert_eq!(item(&w, 0, ty).unwrap().start_price, 1000);
    testkit::run(&mut w, 50);
    assert!(credits(&w, 0) < 10000);
    assert!(issue(&mut w, 0, Order::Cancel { what: ty }));
    step(&mut w);
    assert_eq!(credits(&w, 0), 10000);

    // Keep an undiscounted control. The free component alone costs more
    // than a hypothetical half-price bundle.
    for discounted in [false, true] {
        let mut w = testkit::game_with(&r, 6, 7);
        let b = testkit::spawn(&mut w, Kind::Building, "TOWER", 0, testkit::mid(6, 0, 0), 0);
        testkit::spawn(&mut w, Kind::Building, "HUT", 1, testkit::mid(6, 2, 1), 0);
        setup::start_game(&mut w);
        ready(&mut w);
        if discounted {
            buy(&mut w, 0);
            buy(&mut w, 1);
        }
        let price = production::price(&w, A, ty);
        assert_eq!(price, 1000);
        for (start_price, extra) in [(200, 0), (201, 1), (price, 1)] {
            let mut open = w.clone();
            open.obj_mut(b).unwrap().econ.start_price = Some(start_price);
            let before = open.objects.len();
            harvest::grand_opening(&mut open, b);
            assert_eq!(open.objects.len(), before + extra);
        }
        w.obj_mut(b).unwrap().econ.start_price = Some(price);
        let cells: Vec<_> = w.cells.grid.iter().map(|(c, _)| c).collect();
        for cell in cells {
            if w.cells
                .list(cell, glasnost_sim::world::Layer::Ground)
                .is_empty()
            {
                testkit::spawn(&mut w, Kind::Building, "HUT", 1, cell, 0);
            }
        }
        let before = credits(&w, 0);
        harvest::grand_opening(&mut w, b);
        assert_eq!(credits(&w, 0) - before, 800);
    }
}

// spec: S-0213 claim 2. Design #632: independent action limits still
// apply with the ordinary pending-order quirk switched off.
#[test]
fn action_limits_apply_per_house_and_per_tick_on_issue_and_load() {
    let mut r = configured(vec![ability("trade", grant(1))]);
    r.globals.quirks.pending_order_limit = false;
    let mut w = game(&r);
    w.houses.resize(17, w.houses[0].clone());
    shroud::start(&mut w);
    setup::start_game(&mut w);
    w.tick = 8;
    for h in 0..16 {
        assert!(issue(&mut w, h, global(0)));
        assert!(!issue(&mut w, h, global(0)));
    }
    assert!(!issue(&mut w, 16, global(0)));
    let mut full = reload(&w);
    force(&mut full, 16, global(0));
    assert!(save::load(&save::save(&full), w.rules_arc(), testkit::catalogue()).is_err());
    orders::apply_pending(&mut w);
    for h in 0..16 {
        assert_eq!(resource(&w, HouseId(h), "ore"), Some(3));
    }
    assert_eq!(resource(&w, HouseId(16), "ore"), Some(2));
}

// spec: S-0213 claims 1, 3. Design #632: listener interest is armed
// during the step, after issue, and never written into a save.
#[test]
fn no_listener_means_no_custom_payment_or_use() {
    let mut custom = ability("event", Effect::Custom);
    custom.charges = Some(2);
    custom.cooldown_ticks = 5;
    custom.cost = Some(Cost::Credits(10));
    let mut w = start(&configured(vec![custom]));
    let before = save::state_hash(&w);
    assert!(issue(&mut w, 0, global(0)));
    orders::apply_pending(&mut w);
    assert_eq!(save::state_hash(&w), before);
    assert!(issue(&mut w, 0, global(0)));
    let interests = listen(&mut w);
    orders::apply_pending(&mut w);
    assert_eq!(w.gameplay_events.as_ref().unwrap().count(interests), 1);
    assert_eq!(status(&w, A, 0, None).charges, Some(1));
    assert_eq!(status(&w, A, 0, None).cooldown, 5);
    assert_eq!(credits(&w, 0), 9990);
    reload(&w);
}
