//! The clocks for these attacks use the actual sprite headers.
//! Exercise the path from the sidebar order to damage with mounted art.
use super::support::{self, PLAYER, SIZE};
use glasnost_sim::{
    combat::effects::Effect,
    orders::{self, Order},
    rules::{Kind, SimRules},
    superweapons::charge,
    testkit::{self, mid, spawn},
    tick,
    world::{ObjectId, World},
};
use glasnost_vfs::theater::Theater;
use std::sync::{Arc, OnceLock};

static RULES: OnceLock<Arc<SimRules>> = OnceLock::new();

// spec: S-0512 claim 14 (fast-forward just the recharge, after the building grants it)
fn strike(building: &str, name: &str) -> (World, ObjectId) {
    let rules = RULES.get_or_init(|| {
        let game = super::imported(Theater::Temperate);
        let resolved =
            glasnost_rules::resolve_ruleset(Some((game.tree, game.provenance)), &[]).unwrap();
        Arc::new(SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash))
    });
    let mut world = support::arena(rules.clone());
    let w = &mut world;
    let target = spawn(w, Kind::Vehicle, "KIHAUL", 1, mid(SIZE, 0, 0), 0);

    let sw = w
        .rules()
        .superweapons
        .types
        .iter()
        .position(|t| t.name == name)
        .unwrap() as u32;
    spawn(w, Kind::Building, building, 0, mid(SIZE, -10, -6), 0);
    for i in 0..4 {
        spawn(
            w,
            Kind::Building,
            "MEPOWR",
            0,
            mid(SIZE, -14, -5 + i * 4),
            0,
        );
    }
    testkit::run(w, 30);
    charge::set_charge(w, PLAYER, sw, 100);
    testkit::run(w, 20);
    assert!(
        charge::offers_targeting(w, PLAYER, sw),
        "{name}: {:?}",
        charge::get(w, PLAYER, sw)
    );
    let cell = mid(SIZE, 0, 0);
    assert!(orders::issue(
        w,
        PLAYER,
        Order::FireSuperweapon { sw, cell }
    ));
    (world, target)
}

// spec: S-0513 claims 7 to 9 and 12, S-0306 claim 25, S-0525 claim 1
#[test]
fn furnace_rocket_launches_then_waits_for_the_fireball_before_damage() {
    let (mut w, b) = strike("KISTRK", "FurnaceRocket");
    let hp = w.obj(b).unwrap().health;
    let r = w.rules_arc();
    let ball = &r.animations[r.anim_index(b"NUKEBALL").unwrap() as usize];
    let frames = ball.frames.unwrap();
    assert!(frames > 1);
    let mut flight = Vec::new();
    let mut fireball = None;
    for t in 0..900 {
        w.effects.clear();
        tick::step(&mut w);
        for shot in w.projectiles.values() {
            let name = r.combat.weapon(shot.weapon).name.as_str();
            if flight.last() != Some(&name) {
                flight.push(name);
            }
        }
        for e in &w.effects {
            if let Effect::Anim { name, .. } = e {
                if name == "NUKEBALL" {
                    assert!(fireball.replace(t).is_none());
                } else if name == "NUKECLD" {
                    assert_eq!(flight, ["FurnaceLift", "NukePayload"]);
                    // spec: S-0109 F1. The fireball runs at one frame per tick.
                    assert_eq!(t, fireball.unwrap() + frames + 1);
                    assert!(
                        glasnost_sim::radiation::centre_field_level(&w, mid(SIZE, 0, 0)).is_some()
                    );
                    assert!(w.obj(b).is_none_or(|o| o.health < hp));
                    return;
                }
            }
        }
        assert_eq!(w.obj(b).unwrap().health, hp);
    }
    panic!("flight {flight:?}, fireball at {fireball:?}, no detonation");
}

// spec: S-0513 claims 17 to 18, S-0612 claims 6 to 10
#[test]
fn the_storm_and_chorus_time_their_strikes_to_their_art() {
    for (building, name, lead, impact) in [
        ("MESTRK", "HaloStorm", "CLOUD", "BOLT"),
        ("VCSTRK", "GrandChorus", "CHORUS1", "CHORUS2"),
    ] {
        let (mut w, victim) = strike(building, name);
        let hp = w.obj(victim).unwrap().health;
        let mut windup = None;
        let mut struck = false;
        for t in 0..800 {
            w.effects.clear();
            tick::step(&mut w);
            for e in &w.effects {
                if let Effect::Anim { name, .. } = e {
                    if name.starts_with(lead) {
                        windup.get_or_insert(t);
                    }
                    if name.starts_with(impact) {
                        assert!(windup.is_some_and(|start| start < t));
                        struck = true;
                    }
                }
            }
            if w.obj(victim).is_none_or(|o| o.health < hp) {
                break;
            }
        }
        assert!(struck, "{name}: lead at {windup:?} but no {impact}");
        let victim = w.obj(victim).unwrap();
        assert!(victim.health < hp, "{name} did no damage");
        if name == "GrandChorus" {
            assert_eq!(victim.owner, Some(PLAYER));
        }
    }
}
