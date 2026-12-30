//! House upgrades on invented data. Exercise real credit, orders,
//! movement and payments, including their disabled counterparts.

mod econ_common;

use econ_common::*;
use glasnost_rules::schema::Ruleset;
use glasnost_rules::sim::{LocomotionClass, Locomotor, MovementZone};
use glasnost_sim::combat::damage::{self, Hit};
use glasnost_sim::econ::{production, setup, stats};
use glasnost_sim::orders::{self, Order};
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::upgrades::{self, Effect::*, UpgradeOffer, Upgrades};
use glasnost_sim::world::{HouseId, HouseRole, ObjectId, Target, World};
use glasnost_sim::{mind, objects, save, testkit, transport};

const A: HouseId = HouseId(0);
const B: HouseId = HouseId(1);

fn configured() -> Ruleset {
    let mut r = ruleset();
    let hover = r.sim.vehicles.get_mut("BOAT").unwrap();
    hover.locomotor = Some(Locomotor::Hover);
    hover.locomotion_class = Some(LocomotionClass::Hover);
    hover.movement_zone = Some(MovementZone::Amphibious);
    r.sim.general.upgrades = Some(Upgrades {
        xp_per_kill: 10,
        tanks: vec!["TANK".into(), "BOAT".into()],
        offers: vec![
            UpgradeOffer {
                effect: TankSpeed,
                cost: 20,
                percent: 5,
            },
            UpgradeOffer {
                effect: InfantryDiscount,
                cost: 20,
                percent: 10,
            },
            UpgradeOffer {
                effect: TankDiscount,
                cost: 40,
                percent: 8,
            },
        ],
    });
    r
}

fn start(r: &Ruleset) -> World {
    let mut w = game(r);
    building(&mut w, "BARRACKS", 0, -8, -4);
    building(&mut w, "WARWORKS", 0, -4, -4);
    building(&mut w, "HUT", 1, 8, 4);
    setup::start_game(&mut w);
    ready(&mut w);
    set_credits(&mut w, 0, 10000);
    w
}

fn xp(w: &World, h: HouseId) -> u32 {
    upgrades::account(w, h).unwrap().xp
}

fn lethal(attacker: Option<ObjectId>, house: Option<HouseId>) -> Hit {
    Hit {
        amount: 10000,
        warhead: None,
        distance: 0,
        attacker,
        house,
        ignore_defences: true,
        no_escape: true,
    }
}

fn unit(w: &mut World, owner: HouseId) -> ObjectId {
    testkit::spawn(
        w,
        Kind::Vehicle,
        "JEEP",
        owner.0,
        testkit::mid(SIZE, 3, 5),
        0,
    )
}

fn earn(w: &mut World, kills: usize) {
    for _ in 0..kills {
        let v = unit(w, B);
        damage::apply(w, v, lethal(None, Some(A)));
    }
}

#[test]
fn hostile_mobile_kills_follow_combat_credit_and_are_not_capped_by_script_events() {
    let mut w = start(&configured());
    let defense = building(&mut w, "TOWER", 0, -4, 6);
    let v = unit(&mut w, B);
    let hit = lethal(Some(defense), None);
    damage::apply(&mut w, v, Hit { amount: 1, ..hit });
    assert_eq!(xp(&w, A), 0);
    damage::apply(&mut w, v, hit);
    damage::apply(&mut w, v, hit);
    assert_eq!(xp(&w, A), 10);
    let own = unit(&mut w, A);
    damage::apply(&mut w, own, lethal(Some(defense), Some(B)));
    assert_eq!(xp(&w, B), 10, "explicit opposing house takes precedence");
    let v = unit(&mut w, B);
    damage::apply(&mut w, v, lethal(Some(ObjectId(u32::MAX)), Some(A)));
    assert_eq!(xp(&w, A), 20);
    for (kind, name) in [(Kind::Infantry, "GRUNT"), (Kind::Aircraft, "PLANE")] {
        let v = testkit::spawn(&mut w, kind, name, 1, testkit::mid(SIZE, 5, 6), 0);
        damage::apply(&mut w, v, hit);
    }
    assert_eq!(xp(&w, A), 40);
    earn(&mut w, 140);
    assert_eq!(xp(&w, A), 1440);
    assert_eq!(stats::of(&w, A).kills, 144);
}

#[test]
fn friendly_uncredited_noncombat_and_nonplayer_losses_do_not_pay() {
    let mut w = start(&configured());
    let hit = lethal(None, Some(A));
    let own = unit(&mut w, A);
    damage::apply(&mut w, own, hit);
    let ally = unit(&mut w, B);
    w.houses[0].allies = vec![B];
    damage::apply(&mut w, ally, hit);
    w.houses[0].allies.clear();
    assert_eq!(
        stats::of(&w, A).kills,
        2,
        "ordinary score still counts allies"
    );
    let b = building(&mut w, "HUT", 1, 2, 4);
    damage::apply(&mut w, b, hit);
    let v = unit(&mut w, B);
    damage::apply(&mut w, v, lethal(None, None));
    let v = unit(&mut w, B);
    mind::set_owner(&mut w, v, Some(A));
    objects::remove(&mut w, v);
    for role in [HouseRole::Neutral, HouseRole::Special] {
        w.houses[1].role = role;
        earn(&mut w, 1);
    }
    w.houses[1].role = HouseRole::Player;
    w.houses[1].econ.setup.observer = true;
    earn(&mut w, 1);
    assert_eq!((xp(&w, A), xp(&w, B)), (0, 0));
}

#[test]
fn passengers_only_pay_when_their_removal_has_a_killer() {
    let mut w = start(&configured());
    let carrier = unit(&mut w, B);
    for credited in [false, true] {
        let passenger = testkit::spawn(
            &mut w,
            Kind::Infantry,
            "GRUNT",
            1,
            testkit::mid(SIZE, 4, 5),
            0,
        );
        transport::board(&mut w, passenger, carrier);
        assert_eq!(transport::passengers(&w, carrier), [passenger]);
        if credited {
            transport::kill_passengers(&mut w, carrier, &lethal(None, Some(A)));
        } else {
            transport::remove_passengers(&mut w, carrier);
        }
        assert!(w.obj(passenger).is_none());
        assert_eq!(xp(&w, A), if credited { 10 } else { 0 });
    }
}

#[test]
fn purchases_are_authoritative_and_checked_at_both_boundaries() {
    let mut w = start(&configured());
    let order = Order::BuyUpgrade(TankSpeed);
    assert!(!issue(&mut w, 0, order.clone()));
    earn(&mut w, 4);
    assert!(!issue(&mut w, 255, order.clone()));
    assert!(!issue(&mut w, 1, order.clone()));
    assert!(issue(&mut w, 0, order.clone()));
    assert!(!issue(&mut w, 0, order.clone()));
    assert!(!issue(&mut w, 0, Order::BuyUpgrade(InfantryDiscount)));
    assert_eq!(xp(&w, A), 40);
    w.houses[0].econ.result.defeated = true;
    orders::apply_pending(&mut w);
    assert_eq!(xp(&w, A), 40);
    assert!(!issue(&mut w, 0, order.clone()));
    w.houses[0].econ.result.defeated = false;
    w.houses[0].econ.setup.observer = true;
    assert!(!issue(&mut w, 0, order.clone()));
    w.houses[0].econ.setup.observer = false;
    assert!(issue(&mut w, 0, order.clone()));
    step(&mut w);
    assert_eq!(xp(&w, A), 20);
    assert!(upgrades::account(&w, A).unwrap().owns(TankSpeed));
    assert!(!issue(&mut w, 0, order));
    assert!(!issue(&mut w, 0, Order::BuyUpgrade(TankDiscount)));
    assert!(issue(&mut w, 0, Order::BuyUpgrade(InfantryDiscount)));
    step(&mut w);
    assert_eq!(xp(&w, A), 0);
    assert!(!upgrades::account(&w, B).unwrap().owns(TankSpeed));
}

#[test]
fn surrender_before_a_purchase_on_the_same_tick_prevents_any_debit() {
    let mut w = start(&configured());
    earn(&mut w, 2);
    assert!(issue(&mut w, 0, Order::Surrender));
    assert!(issue(&mut w, 0, Order::BuyUpgrade(TankSpeed)));
    orders::apply_pending(&mut w);
    assert!(!upgrades::active_for(&w, A));
    assert_eq!(xp(&w, A), 20);
    assert!(!upgrades::account(&w, A).unwrap().owns(TankSpeed));
}

#[test]
fn inactive_matches_and_unlisted_offers_refuse_purchases() {
    let mut r = configured();
    r.sim.general.upgrades.as_mut().unwrap().offers.pop();
    let mut sandbox = game(&r);
    ready(&mut sandbox);
    let mut deathmatch = game(&r);
    deathmatch.econ.settings.mode = glasnost_sim::deathmatch::Mode::Deathmatch(vec![]);
    setup::start_game(&mut deathmatch);
    for mut w in [sandbox, deathmatch, start(&ruleset())] {
        assert!(upgrades::rules(&w).is_none());
        assert!(!issue(&mut w, 0, Order::BuyUpgrade(TankSpeed)));
    }
    let mut w = start(&r);
    earn(&mut w, 4);
    assert!(!issue(&mut w, 0, Order::BuyUpgrade(TankDiscount)));
}

#[test]
fn a_discount_respects_in_progress_work_and_changes_new_payments() {
    let mut w = start(&configured());
    let grunt = t(&w, Kind::Infantry, "GRUNT");
    let tank = t(&w, Kind::Vehicle, "TANK");
    let jeep = t(&w, Kind::Vehicle, "JEEP");
    earn(&mut w, 6);
    assert!(issue(&mut w, 0, Order::Build { what: grunt }));
    testkit::run(&mut w, 50);
    assert!(credits(&w, 0) < 10000);
    assert!(issue(&mut w, 0, Order::BuyUpgrade(InfantryDiscount)));
    step(&mut w);
    assert_eq!(production::price(&w, A, grunt), 900);
    assert_eq!(production::price(&w, B, grunt), 1000);
    assert_eq!(item(&w, 0, grunt).unwrap().start_price, 1000);
    assert!(issue(&mut w, 0, Order::Cancel { what: grunt }));
    step(&mut w);
    assert_eq!(credits(&w, 0), 10000);
    assert!(issue(&mut w, 0, Order::BuyUpgrade(TankDiscount)));
    step(&mut w);
    assert_eq!(production::price(&w, A, tank), 920);
    assert_eq!(production::price(&w, A, jeep), 500);
    assert!(issue(&mut w, 0, Order::Build { what: grunt }));
    step(&mut w);
    assert_eq!(item(&w, 0, grunt).unwrap().owed, 900);
    run_to_done(&mut w, 0, grunt, 1500).expect("infantry production finishes");
    assert_eq!(credits(&w, 0), 9100);
}

#[test]
fn slow_drive_and_hover_tanks_travel_farther_but_other_vehicles_do_not() {
    for name in ["TANK", "BOAT", "JEEP"] {
        let mut a = start(&configured());
        let v = testkit::spawn(
            &mut a,
            Kind::Vehicle,
            name,
            0,
            testkit::mid(SIZE, -10, 0),
            64,
        );
        earn(&mut a, 2);
        let mut b = a.clone();
        assert!(issue(&mut b, 0, Order::BuyUpgrade(TankSpeed)));
        for w in [&mut a, &mut b] {
            assert!(issue(
                w,
                0,
                Order::Behaviour {
                    actor: v,
                    behaviour: Behaviour::Move,
                    target: None,
                    attack_move: false,
                    dest: Some(Target::Cell(testkit::mid(SIZE, 10, 0)))
                }
            ));
            testkit::run(w, 150);
        }
        let plain = a.obj(v).unwrap().pos.x;
        let fast = b.obj(v).unwrap().pos.x;
        if name == "JEEP" {
            assert_eq!(fast, plain);
        } else {
            assert!(fast > plain, "{name} upgraded {fast} vs plain {plain}");
        }
        let bytes = save::save(&b);
        let mut loaded = save::load(&bytes, b.rules_arc(), testkit::catalogue()).unwrap();
        assert_eq!(save::state_hash(&b), save::state_hash(&loaded));
        testkit::run(&mut b, 25);
        testkit::run(&mut loaded, 25);
        assert_eq!(save::state_hash(&b), save::state_hash(&loaded));
    }
}

#[test]
fn a_crush_without_a_hit_awards_the_crusher() {
    let mut r = configured();
    r.sim.infantry.get_mut("GRUNT").unwrap().crushable = Some(true);
    let mut w = start(&r);
    let at = testkit::mid(SIZE, 3, 5);
    let victim = testkit::spawn(&mut w, Kind::Infantry, "GRUNT", 1, at, 0);
    let crusher = testkit::spawn(&mut w, Kind::Vehicle, "CRUSHER", 0, at, 0);
    glasnost_sim::crush::at_cell_centre(&mut w, crusher);
    assert!(w.obj(victim).is_none());
    assert_eq!(xp(&w, A), 10);
}

#[test]
fn a_queued_unit_gets_the_price_in_force_when_its_turn_starts() {
    let mut w = start(&configured());
    earn(&mut w, 2);
    let grunt = t(&w, Kind::Infantry, "GRUNT");
    for _ in 0..2 {
        assert!(issue(&mut w, 0, Order::Build { what: grunt }));
        step(&mut w);
    }
    assert!(issue(&mut w, 0, Order::BuyUpgrade(InfantryDiscount)));
    step(&mut w);
    assert_eq!(item(&w, 0, grunt).unwrap().start_price, 1000);
    for _ in 0..1500 {
        step(&mut w);
        if let Some(i) = item(&w, 0, grunt)
            && i.start_price == 900
        {
            assert_eq!(credits(&w, 0), 9000 - (900 - i.owed));
            return;
        }
    }
    panic!("queued item never started at its discounted price");
}

#[test]
fn pending_orders_resume_once_and_malformed_saves_are_refused() {
    let mut w = start(&configured());
    earn(&mut w, 3);
    // The last victim is still a leftover. Taking a snapshot here should
    // be just as safe as taking it after the next tick has run.
    assert!(issue(&mut w, 0, Order::BuyUpgrade(TankSpeed)));
    let bytes = save::save(&w);
    let load = |b: &[u8]| save::load(b, w.rules_arc(), testkit::catalogue());
    let mut loaded = load(&bytes).unwrap();
    assert_eq!(xp(&loaded, A), 30);
    assert!(load(&bytes[..bytes.len() - 1]).is_err());
    let mut padded = bytes.clone();
    padded.push(0);
    assert!(load(&padded).is_err());
    assert!(save::load(&bytes, start(&ruleset()).rules_arc(), testkit::catalogue()).is_err());
    let mut missing = w.clone();
    missing.upgrades = None;
    assert!(load(&save::save(&missing)).is_err());
    let mut double = w.clone();
    force(&mut double, 0, Order::BuyUpgrade(InfantryDiscount));
    assert!(load(&save::save(&double)).is_err());
    step(&mut w);
    step(&mut loaded);
    assert_eq!(xp(&loaded, A), 10);
    assert_eq!(save::state_hash(&w), save::state_hash(&loaded));
    assert_eq!(xp(&start(&configured()), A), 0);
}

mod structures_common;

#[test]
fn the_real_occupants_pay_once_even_with_reversed_assault_statistics() {
    use glasnost_sim::structures::garrison;
    use structures_common::{game_on, put};
    for reversed in [true, false] {
        let mut r = structures_common::ruleset();
        r.globals.quirks.assaulter_reversed_kill_credit = reversed;
        r.sim.general.upgrades = configured().sim.general.upgrades;
        let mut w = game_on(&r, Default::default());
        let hut = put(&mut w, Kind::Building, "HUT", 2, 0, 0);
        for _ in 0..2 {
            let defender = put(&mut w, Kind::Infantry, "GARRISONER", 1, -6, -6);
            assert!(garrison::attempt(&mut w, defender, hut));
        }
        testkit::run(&mut w, 2);
        setup::start_game(&mut w);
        let assault = put(&mut w, Kind::Infantry, "ASSAULT", 0, -6, 0);
        garrison::attempt(&mut w, assault, hut);
        assert!(w.obj(assault).unwrap().on_map);
        assert_eq!((xp(&w, A), xp(&w, B)), (20, 0));
        assert_eq!(w.houses[1].combat.kills, if reversed { 2 } else { 0 });
        damage::apply(&mut w, assault, lethal(None, Some(B)));
        assert_eq!(xp(&w, B), 10, "the survivor is still a valid victim");
    }
}
