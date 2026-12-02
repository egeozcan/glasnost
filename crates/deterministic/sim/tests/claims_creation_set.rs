//! Claim tests of the creation set (S-0611 claim 14 and F5, S-0506 claim 1,
//! S-0402 claim 19) on invented types of the testkit's combat ruleset:
//! every name and number here is made up; no game data.
//!
//! Added types:
//! - aircraft DRONEPLANE (plain), DRONESWARM (names slave type SLAVEMAN, count 1), LOOP
//!   (spawns LOOP, count 2: a cycle);
//! - infantry SLAVEMAN (plain), SELF (names slave type SELF, count 2: a cycle);
//! - vehicles SPAWNER (spawns DRONEPLANE ×2, slaves SLAVEMAN ×3), NESTER (spawns DRONESWARM ×2,
//!   slaves SLAVEMAN ×1).

use glasnost_rules::schema::Ruleset;
use glasnost_rules::sim::UnitType;
use glasnost_sim::objects;
use glasnost_sim::rules::Kind;
use glasnost_sim::testkit;
use glasnost_sim::world::{HouseId, ObjectId, World};

const ALPHA: HouseId = HouseId(0);

fn aircraft() -> UnitType {
    UnitType {
        strength: Some(50),
        speed: Some(10),
        ..Default::default()
    }
}

fn rules() -> Ruleset {
    let mut r = testkit::combat_ruleset();
    let push = |r: &mut Ruleset, reg: &str, n: &str| {
        r.registries.entry(reg.into()).or_default().push(n.into());
    };
    for n in ["DRONEPLANE", "DRONESWARM", "LOOP"] {
        push(&mut r, "aircraft", n);
    }
    for n in ["SLAVEMAN", "SELF"] {
        push(&mut r, "infantry", n);
    }
    for n in ["SPAWNER", "NESTER"] {
        push(&mut r, "vehicles", n);
    }
    let walker = r.sim.infantry["WALKER"].clone();
    let cart = r.sim.vehicles["CART"].clone();
    let s = &mut r.sim;
    s.aircraft.insert("DRONEPLANE".into(), aircraft());
    let mut drs = aircraft();
    drs.econ.enslaves = Some("SLAVEMAN".into());
    drs.econ.slaves_number = Some(1);
    s.aircraft.insert("DRONESWARM".into(), drs);
    let mut lp = aircraft();
    lp.combat.spawns = Some("LOOP".into());
    lp.combat.spawns_number = Some(2);
    s.aircraft.insert("LOOP".into(), lp);
    s.infantry.insert("SLAVEMAN".into(), walker.clone());
    let mut slf = walker;
    slf.econ.enslaves = Some("SELF".into());
    slf.econ.slaves_number = Some(2);
    s.infantry.insert("SELF".into(), slf);
    let mut spw = cart.clone();
    spw.combat.spawns = Some("DRONEPLANE".into());
    spw.combat.spawns_number = Some(2);
    spw.econ.enslaves = Some("SLAVEMAN".into());
    spw.econ.slaves_number = Some(3);
    s.vehicles.insert("SPAWNER".into(), spw);
    let mut nst = cart;
    nst.combat.spawns = Some("DRONESWARM".into());
    nst.combat.spawns_number = Some(2);
    nst.econ.enslaves = Some("SLAVEMAN".into());
    nst.econ.slaves_number = Some(1);
    s.vehicles.insert("NESTER".into(), nst);
    r
}

fn game(r: &Ruleset) -> World {
    testkit::game_with(r, 30, 7)
}

fn create(w: &mut World, kind: Kind, name: &str) -> ObjectId {
    let ti = w.rules().index_of(kind, name).unwrap();
    objects::create(w, kind, ti, Some(ALPHA))
}

fn type_name(w: &World, id: ObjectId) -> (Kind, u32) {
    let o = w.obj(id).unwrap();
    (o.kind, o.type_index)
}

fn ty(w: &World, kind: Kind, name: &str) -> (Kind, u32) {
    (kind, w.rules().index_of(kind, name).unwrap())
}

/// Creates `name` and returns the new objects in creation-number order,
/// checking that each took one raw draw followed by its number: the report
/// value of the i-th new object is the i-th raw value drawn (S-0202
/// claim 10).
fn create_set(w: &mut World, kind: Kind, name: &str) -> Vec<ObjectId> {
    let mut rng = w.rng.clone();
    let first = w.next_id;
    let taken = w.rng.taken();
    let root = create(w, kind, name);
    let made: Vec<ObjectId> = w.objects.range(root..).map(|(&k, _)| k).collect();
    assert_eq!(made[0], root);
    assert_eq!(w.next_id - first, made.len() as u32, "one number each");
    assert_eq!(
        w.rng.taken() - taken,
        made.len() as u64,
        "one raw draw each"
    );
    for &id in &made {
        let x = rng.raw();
        assert_eq!(
            w.obj(id).unwrap().report_value,
            (x & 0xFFFF) as u16,
            "each member's draw comes before its number, in creation order"
        );
    }
    made
}

// spec: S-0506 claim 1 (each initial slot object takes one raw creation draw and one creation number after the spawner's, in increasing slot index; all of them precede the spawner's initial slaves)
// spec: S-0611 claim 14 and F5 (C(o) = ⟨raw(o), num(o)⟩ · C(s₁) · … · C(s_N) · C(v₁) · … · C(v_M); every member owned by the same house)
#[test]
fn s0506_claim_1_slot_objects_before_slaves() {
    let r = rules();
    let mut w = game(&r);
    let made = create_set(&mut w, Kind::Vehicle, "SPAWNER");
    assert_eq!(made.len(), 1 + 2 + 3);
    let c = w.obj(made[0]).unwrap().spawn.clone().unwrap();
    let slots: Vec<ObjectId> = c.slots.iter().map(|s| s.object.unwrap()).collect();
    assert_eq!(slots, made[1..3], "slot objects in increasing slot index");
    let g = glasnost_sim::econ::slaves::group_of(&w, made[0]).unwrap();
    let slaves: Vec<ObjectId> = g.members.iter().map(|m| m.id.unwrap()).collect();
    assert_eq!(
        slaves,
        made[3..6],
        "slaves after every slot object, in place order"
    );
    for &id in &made {
        assert_eq!(w.obj(id).unwrap().owner, Some(ALPHA));
    }
}

// spec: S-0402 claim 19 (the initial slaves' draws and numbers follow the master's and those of its initial spawn-slot objects; nested creation sets complete before the next slot or place)
// spec: S-0611 F5 (nested: each slot object's slave directly follows that slot object)
#[test]
fn s0402_claim_19_slaves_after_nested_slot_sets() {
    let r = rules();
    let mut w = game(&r);
    let made = create_set(&mut w, Kind::Vehicle, "NESTER");
    let drs = ty(&w, Kind::Aircraft, "DRONESWARM");
    let slv = ty(&w, Kind::Infantry, "SLAVEMAN");
    let kinds: Vec<(Kind, u32)> = made.iter().map(|&id| type_name(&w, id)).collect();
    assert_eq!(
        kinds[1..],
        [drs, slv, drs, slv, slv],
        "slot 0, its slave, slot 1, its slave, then the master's slave"
    );
    let slaves = glasnost_sim::econ::slaves::slaves_of;
    assert_eq!(slaves(&w, made[1]), vec![made[2]]);
    assert_eq!(slaves(&w, made[3]), vec![made[4]]);
    assert_eq!(slaves(&w, made[0]), vec![made[5]]);
    for &s in &[made[2], made[4], made[5]] {
        let o = w.obj(s).unwrap();
        // spec: S-0402 claim 19 (inside, off the map, owned by the master's house)
        assert!(!o.on_map);
        assert_eq!(o.owner, Some(ALPHA));
    }
}

// spec: S-0402 claim 19 and S-0611 claim 14 (a created infantry object whose type names a slave type gets its group: the made infantry type's slaves)
#[test]
fn s0402_claim_19_infantry_master_gets_its_group() {
    let mut r = rules();
    r.sim.infantry.get_mut("SELF").unwrap().econ.enslaves = Some("SLAVEMAN".into());
    let mut w = game(&r);
    let made = create_set(&mut w, Kind::Infantry, "SELF");
    assert_eq!(made.len(), 3);
    assert_eq!(
        glasnost_sim::econ::slaves::slaves_of(&w, made[0]),
        made[1..]
    );
}

// spec: S-0611 claim 14 and F5 (revision 4, Q-1530 answered: a chain of spawned and slave types leading back to a type already in it: the importer warns; the cycle-closing object takes its own draw and number but gets neither a spawn controller nor a slave group)
// spec: S-0402 claim 19 (revision 34: bad-data type cycles, the same rule from the slave side)
#[test]
fn s0611_f5_cycles_end() {
    let r = rules();
    let mut w = game(&r);
    let warnings = w.rules().missiles.warnings.clone();
    assert_eq!(warnings.len(), 2, "{warnings:?}");
    let made = create_set(&mut w, Kind::Aircraft, "LOOP");
    assert_eq!(made.len(), 3, "the spawner and its two slot objects");
    assert!(w.obj(made[0]).unwrap().spawn.is_some());
    for &x in &made[1..] {
        assert!(w.obj(x).unwrap().spawn.is_none(), "no spawn controller");
    }
    let made = create_set(&mut w, Kind::Infantry, "SELF");
    assert_eq!(made.len(), 3, "the master and its two slaves");
    for &x in &made[1..] {
        assert!(glasnost_sim::econ::slaves::group_of(&w, x).is_none());
    }
    // A type outside any cycle draws no warning.
    let mut r = rules();
    r.sim.aircraft.get_mut("LOOP").unwrap().combat.spawns = Some("DRONEPLANE".into());
    r.sim.infantry.get_mut("SELF").unwrap().econ.enslaves = Some("SLAVEMAN".into());
    let w = game(&r);
    assert!(w.rules().missiles.warnings.is_empty());
}

/// [`rules`] plus a mixed cycle (S-0611 scenario MU14): infantry MIXINFANTRY spawns
/// aircraft MIXAIR ×1 and enslaves SLAVEMAN ×1; MIXAIR enslaves MIXINFANTRY ×1. All invented.
fn mixed_rules() -> Ruleset {
    let mut r = rules();
    r.registries
        .entry("aircraft".into())
        .or_default()
        .push("MIXAIR".into());
    r.registries
        .entry("infantry".into())
        .or_default()
        .push("MIXINFANTRY".into());
    let mut mxa = aircraft();
    mxa.econ.enslaves = Some("MIXINFANTRY".into());
    mxa.econ.slaves_number = Some(1);
    r.sim.aircraft.insert("MIXAIR".into(), mxa);
    let mut mxi = r.sim.infantry["SLAVEMAN"].clone();
    mxi.combat.spawns = Some("MIXAIR".into());
    mxi.combat.spawns_number = Some(1);
    mxi.econ.enslaves = Some("SLAVEMAN".into());
    mxi.econ.slaves_number = Some(1);
    r.sim.infantry.insert("MIXINFANTRY".into(), mxi);
    r
}

// spec: S-0611 claim 14 and F5 (revision 4, Q-1530, scenario MU14's mixed cycle: the repeated type has both spawned and slave settings; the cycle-closing object takes its draw and number in F5 order but gets neither a spawn controller nor a slave group, so it has no slots and no places; the exception is that object's, not its type's)
// spec: S-0402 claim 19 (revision 34: the cycle-closing object cannot later replace slaves or regenerate slot objects)
#[test]
fn s0611_f5_mixed_cycle_closer_keeps_no_controller_or_group() {
    let r = mixed_rules();
    let mut w = game(&r);
    assert!(
        w.rules()
            .missiles
            .warnings
            .iter()
            .any(|m| m.contains("closes a cycle")),
        "the importer warns"
    );
    let made = create_set(&mut w, Kind::Infantry, "MIXINFANTRY");
    let mxi = ty(&w, Kind::Infantry, "MIXINFANTRY");
    let mxa = ty(&w, Kind::Aircraft, "MIXAIR");
    let slv = ty(&w, Kind::Infantry, "SLAVEMAN");
    let kinds: Vec<(Kind, u32)> = made.iter().map(|&id| type_name(&w, id)).collect();
    assert_eq!(
        kinds,
        [mxi, mxa, mxi, slv],
        "the root, its slot object, that slot object's slave (the closer), then the root's slave"
    );
    let slaves = glasnost_sim::econ::slaves::slaves_of;
    // The root, of the same type as the closer, keeps both.
    assert!(w.obj(made[0]).unwrap().spawn.is_some());
    assert_eq!(slaves(&w, made[0]), vec![made[3]]);
    assert_eq!(slaves(&w, made[1]), vec![made[2]]);
    let closer = made[2];
    let check = |w: &World| {
        assert!(
            w.obj(closer).unwrap().spawn.is_none(),
            "no spawn controller"
        );
        assert!(
            glasnost_sim::econ::slaves::group_of(w, closer).is_none(),
            "no slave group"
        );
    };
    check(&w);
    // Nothing fills it later.
    let count = w.objects.len();
    for _ in 0..300 {
        glasnost_sim::tick::step(&mut w);
    }
    check(&w);
    assert_eq!(w.objects.len(), count, "no later fill");
    // From the same seed: the same numbers and draws.
    let mut replay = game(&r);
    assert_eq!(create_set(&mut replay, Kind::Infantry, "MIXINFANTRY"), made);
}

// spec: S-0611 F5 (revision 4, scenario MU14's acyclic control: a type repeated outside its own ancestry is not a cycle; sibling slot objects of one type each keep their own slave group and children)
#[test]
fn s0611_f5_shared_descendant_is_not_a_cycle() {
    let r = rules();
    let mut w = game(&r);
    let made = create_set(&mut w, Kind::Vehicle, "NESTER");
    let slaves = glasnost_sim::econ::slaves::slaves_of;
    for (slot, slave) in [(made[1], made[2]), (made[3], made[4])] {
        assert!(glasnost_sim::econ::slaves::group_of(&w, slot).is_some());
        assert_eq!(slaves(&w, slot), vec![slave]);
    }
}
