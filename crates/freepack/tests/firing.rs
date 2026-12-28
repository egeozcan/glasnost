//! Exercise the free pack's firing chains through clicks, orders and normal
//! simulation ticks. Read the actual imported slots, including occupants.
//! Only the Burner death test supplies its own killing blow.
use std::collections::BTreeSet;
use std::sync::{Arc, OnceLock};

use glasnost_convert::{
    convert,
    inputs::{InputFile, Inputs},
};
use glasnost_freepack::rules;
use glasnost_sim::{
    combat::{data::WeaponId, effects::Effect, weapon},
    jump, orders,
    rules::{Kind, SimRules},
    targeting::{self, Action, ClickOn},
    testkit::{self, mid, spawn},
    tick,
    world::{HouseId, ObjectId, Target, World},
};

mod support;
use support::{PLAYER, SIZE};

fn rules_with(files: &glasnost_convert::user_rules::RuleFiles) -> Arc<SimRules> {
    let file = |name: &str, text: String| {
        Some(InputFile {
            name: name.into(),
            origin: "free pack".into(),
            bytes: text.into_bytes(),
        })
    };
    let inputs = Inputs {
        base: file("rulesmd.ini", rules::rules_ini()),
        art: file("artmd.ini", rules::art_ini()),
        ..Default::default()
    };
    let mut pack = convert(&inputs, &Default::default());
    let resolved = files
        .resolve_import(
            &mut pack,
            glasnost_rules::layers::Layers::REFERENCE,
            Default::default(),
            false,
        )
        .unwrap();
    Arc::new(SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash))
}

fn arena() -> World {
    static RULES: OnceLock<Arc<SimRules>> = OnceLock::new();
    let r = RULES.get_or_init(|| rules_with(&Default::default()));
    support::arena(r.clone())
}

#[derive(Clone, Copy, Debug)]
struct Mount<'a> {
    unit: &'a str,
    kind: Kind,
    weapon: WeaponId,
    slot: Option<usize>, // None for the weapon fired from a window
}

// spec: S-0308 claim 1 (slots), S-0301 claim 20 (occupants)
fn mounts(r: &SimRules) -> Vec<Mount<'_>> {
    let mobile = r
        .infantry
        .iter()
        .chain(&r.vehicles)
        .chain(&r.aircraft)
        .map(|u| (u.name.as_str(), u.kind, &u.combat));
    let buildings = r
        .buildings
        .iter()
        .map(|b| (b.name.as_str(), Kind::Building, &b.combat));
    let mut list = Vec::new();
    for (unit, kind, combat) in mobile.chain(buildings) {
        for (i, &w) in combat.slots.iter().enumerate() {
            if let Some(weapon) = w {
                list.push(Mount {
                    unit,
                    kind,
                    weapon,
                    slot: Some(i),
                });
            }
        }
        if let Some(weapon) = combat.occupy_weapon {
            list.push(Mount {
                unit,
                kind,
                weapon,
                slot: None,
            });
        }
    }
    list
}

/// A successful hit alone cannot tell us whether the shot left the gun.
/// Place the unit facing east, as in the assembled model, and check both
/// sides of a burst in three dimensions, even when the hull would hide a gap.
// spec: S-0313 claims 1-3 (pivot, lateral sign), S-0105 claims 6, 42 (elevation, banking)
#[test]
fn shots_start_on_their_models() {
    use glasnost_freepack::{solid::V, units};
    use glasnost_render::voxel;
    use glasnost_sim::combat::position::fire_point;

    let base = arena();
    let rules = rules::rules_ini();
    for m in mounts(base.rules()) {
        if !matches!(m.kind, Kind::Vehicle | Kind::Aircraft) {
            continue;
        }
        let craft = units::craft(m.unit);
        // The assembled model already includes the barrel's pitch.
        let slot = m.slot.unwrap();
        let model = if let (0, Some(barrel)) = (slot, &craft.barrel) {
            assert_eq!(
                rules::value(&rules, m.unit, "FireAngle").as_deref(),
                Some("0"),
                "{}",
                m.unit
            );
            barrel.mirror_y()
        } else if let Some(turret) = &craft.turret {
            turret.mirror_y()
        } else {
            craft.whole()
        };
        let balls = model.balls();
        let mut world = base.clone();
        let id = m.place(&mut world);
        let p = world.obj(id).unwrap().pos;
        let weapon = world.rules().combat.weapon(m.weapon);
        for shot in 0..weapon.burst.clamp(1, 2) {
            let q = fire_point(&world, id, slot, shot);
            let at = V((q.x - p.x) as f32, (q.y - p.y) as f32, (q.z - p.z) as f32);
            // Allow rounding to whole leptons. A bomb releases just below
            // the two racks, within two pixels of them.
            let r = if m.unit == "KIBOMB" { 12.0 } else { 1.0 };
            let offsets = [-r, 0.0, r];
            let touches = offsets.iter().any(|&x| {
                offsets.iter().any(|&y| {
                    offsets.iter().any(|&z| {
                        model
                            .sample(&balls, (at + V(x, y, z)).times(1.0 / 256.0))
                            .is_some()
                    })
                })
            });
            assert!(touches, "{} {} round {shot} at {at:?}", m.unit, weapon.name);
            if m.kind == Kind::Aircraft {
                // Pitch and bank tilt the plane but leave its weapon offsets
                // level. Keep the two within about two pixels in a turn.
                for turn in [-1, 0, 1] {
                    let pose = support::flight(&rules, m.unit, turn);
                    let tilt = voxel::flying_body_local(16384, &pose, &Default::default());
                    let [x, y, z] = tilt.apply([at.0, -at.1, at.2]);
                    let gap = (at - V(x, -y, z)).len();
                    assert!(gap < 14.0, "{} turn {turn} misses by {gap} leptons", m.unit);
                }
            }
        }
    }
}

/// Expected roles, independent of the projectile flags being tested.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Role {
    Surface,
    Dual,
    Split,
    Interceptor,
}

impl Mount<'_> {
    fn role(self) -> Role {
        match self.unit {
            "MEARC" | "KIBOIL" | "VCSPIT" | "MEKITE" | "KIGYRO" | "VCWASP" => Role::Dual,
            "MEAUREL" | "MEVIGIL" | "MEKEEL" | "KIANVIL" | "KIRATTLE" | "KITUG" | "VCBEHEM"
            | "VCTHORN" | "VCEEL" => Role::Split,
            "MEFLAK" | "KIFLAK" | "VCFLAK" => Role::Interceptor,
            _ => Role::Surface,
        }
    }

    fn air_only(self) -> bool {
        self.role() == Role::Interceptor || (self.role() == Role::Split && self.slot == Some(1))
    }

    fn place(self, w: &mut World) -> ObjectId {
        let a = spawn(w, self.kind, self.unit, 0, mid(SIZE, 0, 0), 16384);
        if self.slot.is_none() {
            let b = spawn(w, Kind::Building, "CVCOTT", 0, mid(SIZE, -1, -1), 16384);
            assert!(glasnost_sim::structures::garrison::attempt(w, a, b));
            return b;
        }
        if self.kind == Kind::Building {
            spawn(w, Kind::Building, "MEPOWR", 0, mid(SIZE, -12, -6), 0);
        }
        let index = w.obj(a).unwrap().type_index;
        if w.rules().unit(self.kind, index).is_some_and(|u| u.jumpjet) {
            jump::start_in_flight(w, a, jump::Phase::Hovering, 600);
        }
        a
    }

    fn distance(self, r: &SimRules) -> i32 {
        if self.slot.is_none() {
            4
        } else if self.kind == Kind::Aircraft {
            8 // approach from outside release range
        } else {
            (r.combat.weapon(self.weapon).range - 100) / 256
        }
    }

    fn enemy(self, w: &mut World, x: i32, y: i32, air: bool) -> ObjectId {
        let (kind, name) = if air {
            (Kind::Vehicle, "MEKITE")
        } else if self.unit == "VCHOUND" {
            (Kind::Infantry, "KISTOKE")
        } else {
            (Kind::Vehicle, "KIHAUL")
        };
        let b = spawn(w, kind, name, 1, mid(SIZE, x, y), 32768);
        if air {
            jump::start_in_flight(w, b, jump::Phase::Hovering, 620);
        }
        b
    }
}

fn order(w: &mut World, house: HouseId, a: ObjectId, click: ClickOn) {
    let response = targeting::click(w, house, &[a], click, Default::default());
    assert!(!response.orders.is_empty(), "no order for {click:?}");
    for o in response.orders {
        assert!(orders::issue(w, house, o));
    }
}

// spec: S-0214 (click), S-0301 claim 20 (launch and animation),
// S-0303 F5 (impact animation), S-0306 (flight)
fn first_hit(w: &mut World, mount: Mount<'_>, a: ObjectId, b: ObjectId, manual: bool) {
    let r = w.rules_arc();
    let wr = r.combat.weapon(mount.weapon);
    let wh = r.combat.warhead_of(mount.weapon).unwrap();
    let name = &wr.name;
    let slot = mount.slot.unwrap_or_default();
    assert_eq!(
        weapon::slot_weapon(w, a, slot),
        Some(mount.weapon),
        "{mount:?}"
    );
    if manual {
        let on = ClickOn::Object(if wr.area_fire { a } else { b });
        let expected = if wr.area_fire {
            Action::AreaAttack
        } else {
            Action::Attack
        };
        assert_eq!(
            targeting::action(w, PLAYER, a, on, Default::default()),
            expected,
            "{mount:?} {name}"
        );
        order(w, PLAYER, a, on);
    }
    let mut launched = None;
    let mut flight = None;
    for t in 1..=240 {
        w.effects.clear();
        tick::step(w);
        for effect in &w.effects {
            if let Effect::Shot {
                firer,
                weapon,
                from,
                target,
                ..
            } = effect
                && *firer == a
            {
                assert_eq!(*weapon, mount.weapon, "wrong weapon for {mount:?} {name}");
                if !wr.area_fire {
                    assert_eq!(*target, Target::Object(b), "{name}");
                }
                assert!(
                    w.effects.iter().any(|e| matches!(e,
                        Effect::ShotAnim { name: cue, pos, .. } if pos == from &&
                            (wr.anim.contains(cue) || wr.occupant_anim.as_ref() == Some(cue))
                    )),
                    "{name}: missing or displaced flash at {from:?}"
                );
                if launched.is_none() {
                    launched = Some(t);
                    // Instant weapons have already detonated on this tick.
                    flight = w
                        .projectiles
                        .values()
                        .find(|p| p.firer == Some(a) && p.weapon == mount.weapon)
                        .map(|p| p.id);
                }
            }
        }
        let landed = w.effects.iter().any(|e| {
            matches!(e,
                Effect::Hit { id, attacker, health, warhead, .. } if *id == b
                    && *attacker == Some(a) && health.0 > health.1 && *warhead == wr.warhead
            )
        });
        // spec: S-0601 claim 5 (takeover replaces damage)
        let captured = name == "ChoirHymn" && w.obj(b).is_some_and(|o| o.owner == Some(PLAYER));
        if landed || captured {
            let start = launched.unwrap_or_else(|| panic!("{name} hit before firing"));
            if let Some(id) = flight {
                assert!(
                    !w.projectiles.contains_key(&id),
                    "{name}: first shot still flying"
                );
            }
            if mount.kind == Kind::Aircraft {
                assert!(start <= 105, "{name} took {start} ticks to line up");
            }
            // The Ironbreaker lobs its shells up to fifteen cells.
            let limit = if name == "DreadShell" { 60 } else { 50 };
            assert!(t - start <= limit, "{name} took {} ticks", t - start);
            // spec: S-0303 F5. Check the actual graded frame for these
            // especially large hits as well as the warhead's allowed list.
            let expected = match name.as_str() {
                "SunLance" => "SUNHIT",
                "SlagMortar" => "SLAGHIT",
                "KrakenGush" => "GUSH",
                _ => &wh.anim_list[(wr.damage as usize / 25).min(wh.anim_list.len() - 1)],
            };
            assert!(
                w.effects.iter().any(|e| matches!(e,
                    Effect::Anim { name, .. } if name == expected
                )),
                "{name}: expected {expected} on the hit tick"
            );
            return;
        }
        // A retry or the other barrel of a burst cannot hide a first
        // projectile that disappears without a hit.
        if launched.is_some() {
            assert!(
                flight.is_some_and(|id| w.projectiles.contains_key(&id)),
                "{mount:?} {name} missed at tick {t}"
            );
        }
    }
    panic!("{mount:?} {name}, manual={manual}, first shot at {launched:?}, no hit");
}

// spec: S-0004 claim 13 (registration), S-0214 and S-0301 (order and shot)
#[test]
fn every_weapon_reaches_the_game_and_every_mount_can_be_ordered_to_fire() {
    let base = arena();
    let r = base.rules();
    let list = mounts(r);
    let mut seen = BTreeSet::new();
    for m in &list {
        let mut w = base.clone();
        let a = m.place(&mut w);
        let b = m.enemy(&mut w, m.distance(r), 0, m.air_only());
        first_hit(&mut w, *m, a, b, true);
        seen.insert(r.combat.weapon(m.weapon).name.as_str());
    }
    assert_eq!(list.len(), 58);
    assert_eq!(seen.len(), 55);
    // Triggered separately by a death below and a silo order in the archive tests.
    seen.extend(["BoilerBurst", "FurnaceLift", "NukePayload"]);
    let mut registered = BTreeSet::new();
    for wr in &r.combat.weapons {
        assert!(
            wr.damage > 0 && wr.projectile.is_some() && wr.warhead.is_some(),
            "{}",
            wr.name
        );
        registered.insert(wr.name.as_str());
    }
    assert_eq!(registered, seen);
}

// spec: S-0309 (target acquisition), S-0308 (slot choice)
#[test]
fn guards_acquire_the_right_target_without_a_click() {
    let base = arena();
    let r = base.rules();
    for m in mounts(r) {
        if m.kind == Kind::Aircraft || r.combat.weapon(m.weapon).area_fire {
            continue;
        }
        let mut w = base.clone();
        let b = m.enemy(&mut w, m.distance(r).min(6), 0, m.air_only());
        let a = m.place(&mut w);
        first_hit(&mut w, m, a, b, false);
    }
}

// spec: S-0306 claim 23, S-0308 (slot choice), S-0501 claim 32
#[test]
fn aircraft_are_valid_targets_only_for_interceptors_and_dual_role_guns() {
    let base = arena();
    let r = base.rules();
    for m in mounts(r) {
        if r.combat.weapon(m.weapon).area_fire {
            continue;
        }
        let mut w = base.clone();
        let a = m.place(&mut w);
        let b = m.enemy(&mut w, 4, 0, true);
        let action = targeting::action(&w, PLAYER, a, ClickOn::Object(b), Default::default());
        assert_eq!(action == Action::Attack, m.role() != Role::Surface, "{m:?}");
        if m.role() == Role::Dual {
            first_hit(&mut w, m, a, b, true);
        }
        if m.role() == Role::Interceptor {
            for (target, y) in [("KIHAUL", 3), ("MEKEEL", 4)] {
                let c = mid(SIZE, 0, y);
                let ground = spawn(&mut w, Kind::Vehicle, target, 1, c, 0);
                if target == "MEKEEL" {
                    w.cells.grid.get_mut(c).unwrap().land = glasnost_map::terrain::land::WATER;
                }
                assert_ne!(
                    targeting::action(&w, PLAYER, a, ClickOn::Object(ground), Default::default()),
                    Action::Attack,
                    "{m:?} vs {target}"
                );
            }
            // Closer surface targets must not distract an idle gun
            // from the aircraft. S-0309 also applies to the guard scan.
            first_hit(&mut w, m, a, b, false);
        }
    }
}

// spec: S-0214 (move order), S-0309 (guards). Get the target underway
// before placing the firer so the guard cannot fire at a stationary unit.
fn crossing_target(w: &mut World, kind: Kind, name: &str, x: i32, ticks: i32) -> ObjectId {
    let b = spawn(w, kind, name, 1, mid(SIZE, x, 0), 32768);
    let y = w.obj(b).unwrap().pos.y;
    order(w, HouseId(1), b, ClickOn::Cell(mid(SIZE, x, 13)));
    testkit::run(w, ticks);
    assert!(w.obj(b).unwrap().pos.y > y);
    b
}

// spec: S-0306 claims 3 and 12 to 15. Infantry are not led. At close
// range a fast thorn can pass the moving soldier between turns.
#[test]
fn infantry_can_hit_a_crossing_soldier_at_close_range() {
    let base = arena();
    for m in mounts(base.rules()) {
        if m.kind != Kind::Infantry || m.slot != Some(0) {
            continue;
        }
        for (target, ticks) in [("VCACOLY", 16), ("MEWARD", 23)] {
            let mut w = base.clone();
            let b = crossing_target(&mut w, Kind::Infantry, target, 2, ticks);
            let a = m.place(&mut w);
            first_hit(&mut w, m, a, b, true);
        }
    }
}

// spec: S-0306 claims 3 and 12 to 15. A car can escape a long lob, but at
// six cells the lead should put it inside the blast from either direction.
#[test]
fn guns_and_artillery_can_intercept_a_crossing_car() {
    let base = arena();
    let r = base.rules();
    for m in mounts(r) {
        let wr = r.combat.weapon(m.weapon);
        if m.air_only() || wr.area_fire || matches!(wr.name.as_str(), "HoundBite" | "ChoirHymn") {
            continue;
        }
        let (front, behind) = if r.combat.projectile_of(m.weapon).unwrap().arcing {
            (6, Some(-6))
        } else {
            // Include a full reversal on a short attack run.
            (
                m.distance(r).min(5),
                (m.kind == Kind::Aircraft).then_some(-3),
            )
        };
        for x in [Some(front), behind].into_iter().flatten() {
            let mut w = base.clone();
            let b = crossing_target(&mut w, Kind::Vehicle, "CVCAR", x, 16);
            let a = m.place(&mut w);
            first_hit(&mut w, m, a, b, true);
        }
    }
}

// spec: S-0301 claim 20 and F7. Go clockwise around the screen, starting
// straight up. This checks both the order of Anim= and the chosen entry.
#[test]
fn directional_flashes_follow_the_barrel() {
    let base = arena();
    let around = [
        (-1, -1),
        (0, -1),
        (1, -1),
        (1, 0),
        (1, 1),
        (0, 1),
        (-1, 1),
        (-1, 0),
    ];
    let weapons = mounts(base.rules());
    for (unit, jet) in [
        ("MEWARD", "IONJET"),
        ("KISTOKE", "GUNJET"),
        ("KIRIVET", "BIGJET"),
        ("VCACOLY", "SAPJET"),
    ] {
        let m = *weapons
            .iter()
            .find(|m| m.unit == unit && m.slot == Some(0))
            .unwrap();
        for (i, (dx, dy)) in around.into_iter().enumerate() {
            let mut w = base.clone();
            let b = m.enemy(&mut w, dx * 2, dy * 2, false);
            // spec: S-0204 F4 and S-0310 claim 2. Start on bearing.
            // A turning turret may fire on the boundary of two facings.
            let facing = ((i + 7) % 8 * 8192) as u16;
            let a = spawn(&mut w, m.kind, unit, 0, mid(SIZE, 0, 0), facing);
            order(&mut w, PLAYER, a, ClickOn::Object(b));
            let flash = (0..60).find_map(|_| {
                w.effects.clear();
                tick::step(&mut w);
                w.effects.iter().find_map(|e| match e {
                    Effect::ShotAnim { name, .. } => Some(name.clone()),
                    _ => None,
                })
            });
            assert_eq!(flash, Some(format!("{jet}{i}")), "{unit} at ({dx}, {dy})");
        }
    }
}

// spec: S-0302 (lethal hit), S-0312 claim 6 (death weapon)
#[test]
fn a_burner_explodes_when_killed() {
    use glasnost_sim::combat::damage::{self, Hit};
    let mut w = arena();
    let burner = spawn(&mut w, Kind::Infantry, "KIBURN", 0, mid(SIZE, 0, 0), 0);
    let enemy = spawn(&mut w, Kind::Infantry, "MEWARD", 1, mid(SIZE, 0, 0), 0);
    let hp = w.obj(enemy).unwrap().health;
    w.effects.clear();
    damage::apply(
        &mut w,
        burner,
        Hit {
            amount: 10_000,
            warhead: None,
            distance: 0,
            attacker: None,
            house: None,
            ignore_defences: true,
            no_escape: true,
        },
    );
    let r = &w.rules().combat;
    let burst = r.weapon(r.weapon_index["BoilerBurst"]);
    assert!(
        w.effects
            .iter()
            .any(|e| matches!(e, Effect::Detonation {damage, ..} if *damage == burst.damage)),
        "{:?}",
        w.effects
    );
    assert!(
        w.effects
            .iter()
            .any(|e| matches!(e, Effect::Anim {name, ..} if name == "BURNPOP"))
    );
    assert!(w.obj(enemy).is_none_or(|o| o.health < hp));
}

// spec: S-0307 claims 1 to 11, S-0214 table C, S-0308 (slot choice)
#[test]
fn the_cursor_respects_dead_zones_and_the_longer_interceptor_range() {
    let base = arena();
    let r = base.rules();
    for m in mounts(r) {
        let wr = r.combat.weapon(m.weapon);
        if wr.min_range > 0 {
            let mut w = base.clone();
            let a = m.place(&mut w);
            for (cells, valid) in [(1, false), (5, true), (18, false)] {
                let b = m.enemy(&mut w, cells, 0, false);
                assert_eq!(
                    targeting::attack_cursor_in_range(&w, &[a], ClickOn::Object(b)),
                    valid,
                    "{m:?} at {cells} cells"
                );
            }
        }
        if m.slot == Some(1) && m.air_only() {
            let mut w = base.clone();
            let a = m.place(&mut w);
            let main = weapon::slot_weapon(&w, a, 0).unwrap();
            let distance = r.combat.weapon(main).range / 256 + 1;
            for air in [false, true] {
                let b = m.enemy(&mut w, distance, 0, air);
                let on = ClickOn::Object(b);
                assert_eq!(
                    weapon::choose_slot(&w, a, Some(Target::Object(b))),
                    usize::from(air),
                    "{m:?}"
                );
                assert_eq!(
                    targeting::attack_cursor_in_range(&w, &[a], on),
                    air,
                    "{m:?} at {distance}, air={air}"
                );
            }
        }
    }
}

// spec: S-0306 claims 12 to 15 and 23 (steering and airborne targets),
// S-0502 claim 16 (an order while hovering).
#[test]
fn interceptors_track_an_aircraft_flying_across_the_line_of_fire() {
    let base = arena();
    let r = base.rules();
    for m in mounts(r) {
        if !r.combat.projectile_of(m.weapon).unwrap().aa {
            continue;
        }
        let mut w = base.clone();
        let b = m.enemy(&mut w, 4, -1, true);
        let y = w.obj(b).unwrap().pos.y;
        order(&mut w, HouseId(1), b, ClickOn::Cell(mid(SIZE, 4, 12)));
        testkit::run(&mut w, 20);
        assert!(w.obj(b).unwrap().pos.y > y && weapon::in_air(&w, b));
        let a = m.place(&mut w);
        first_hit(&mut w, m, a, b, true);
    }
}

// spec: S-0501 (take-off and flight), S-0306 claims 14, 15, 20 and 23.
// A plane flies faster and higher than a jump jet. Bring it to the same
// crossing point before placing the launcher so guards cannot fire early.
#[test]
fn all_air_defenses_can_intercept_a_fixed_wing_pass() {
    let base = arena();
    let r = base.rules();
    for plane in ["MESWIFT", "KIBOMB", "VCMOTH"] {
        for x in [2, -2] {
            let mut lane = base.clone();
            let b = spawn(
                &mut lane,
                Kind::Aircraft,
                plane,
                1,
                mid(SIZE, x, -10),
                49152,
            );
            order(&mut lane, HouseId(1), b, ClickOn::Cell(mid(SIZE, x, 13)));
            let crossing = mid(SIZE, x, -2).y;
            for _ in 0..180 {
                tick::step(&mut lane);
                if lane.obj(b).unwrap().pos.cell().y >= crossing {
                    break;
                }
            }
            assert_eq!(lane.obj(b).unwrap().pos.cell().y, crossing, "{plane}");
            assert!(weapon::in_air(&lane, b), "{plane}");
            for m in mounts(r) {
                if m.air_only() || m.role() == Role::Dual {
                    let mut w = lane.clone();
                    let a = m.place(&mut w);
                    first_hit(&mut w, m, a, b, true);
                }
            }
        }
    }
}

// spec: S-0214 (force fire), S-0303 claim 21 and F5 (water and naval hits).
#[test]
fn shooting_water_splashes_but_hitting_a_ship_shows_the_hit() {
    let base = arena();
    let r = base.rules();
    for m in mounts(r) {
        if !matches!(
            m.unit,
            "MEKEEL" | "KITUG" | "VCEEL" | "KIDREAD" | "VCKRAKEN"
        ) || m.slot != Some(0)
        {
            continue;
        }
        let wr = r.combat.weapon(m.weapon);
        for at_ship in [true, false] {
            let mut w = base.clone();
            let a = m.place(&mut w);
            let c = mid(SIZE, 6, 0);
            let target = at_ship.then(|| spawn(&mut w, Kind::Vehicle, "VCKRAKEN", 1, c, 0));
            w.cells.grid.get_mut(c).unwrap().land = glasnost_map::terrain::land::WATER;
            if let Some(b) = target {
                first_hit(&mut w, m, a, b, true);
                continue;
            }
            let mods = targeting::Modifiers {
                force_fire: true,
                ..Default::default()
            };
            let click = targeting::click(&w, PLAYER, &[a], ClickOn::Cell(c), mods);
            assert!(!click.orders.is_empty(), "{m:?}");
            for o in click.orders {
                assert!(orders::issue(&mut w, PLAYER, o));
            }
            let mut splash = false;
            for _ in 0..100 {
                w.effects.clear();
                tick::step(&mut w);
                if w.effects.iter().any(|e| {
                    matches!(e, Effect::Anim { name, pos, .. }
                    if name.starts_with("SPLASH") && pos.cell() == c)
                }) {
                    splash = true;
                    break;
                }
            }
            assert!(splash, "{}: no splash at target", wr.name);
        }
    }
}

// spec: S-0313 claims 1 to 3 (successive rounds use opposite lateral offsets)
#[test]
fn paired_guns_alternate_barrels() {
    for name in ["KIANVIL", "KIDREAD"] {
        let mut w = arena();
        let a = spawn(&mut w, Kind::Vehicle, name, 0, mid(SIZE, 0, 0), 16384);
        let b = spawn(&mut w, Kind::Vehicle, "KIHAUL", 1, mid(SIZE, 5, 0), 0);
        order(&mut w, PLAYER, a, ClickOn::Object(b));
        let mut offsets = Vec::new();
        for _ in 0..15 {
            w.effects.clear();
            tick::step(&mut w);
            for e in &w.effects {
                if let Effect::Shot { firer, from, .. } = e
                    && *firer == a
                {
                    offsets.push(from.y - w.obj(a).unwrap().pos.y);
                }
            }
        }
        assert_eq!(offsets.len(), 2, "{name}");
        assert!(offsets[0] * offsets[1] < 0, "{name}: {offsets:?}");
    }
}

// spec: S-0215 (deploying on the unit's own cell), S-0303 (AffectsAllies)
#[test]
fn the_cantor_can_shriek_without_hitting_allies_and_move_away() {
    let mut w = arena();
    let singer = spawn(&mut w, Kind::Infantry, "VCCANTOR", 0, mid(SIZE, 0, 0), 0);
    let ally = spawn(&mut w, Kind::Vehicle, "KIHAUL", 0, mid(SIZE, -2, 0), 0);
    let near = spawn(&mut w, Kind::Vehicle, "KIHAUL", 1, mid(SIZE, 2, 0), 0);
    let far = spawn(&mut w, Kind::Vehicle, "KIHAUL", 1, mid(SIZE, 3, 0), 0);
    let healthy = w.obj(ally).unwrap().health;
    let start = w.obj(singer).unwrap().pos;
    order(&mut w, PLAYER, singer, ClickOn::Object(singer));
    testkit::run(&mut w, 10);
    assert_eq!(w.obj(ally).unwrap().health, healthy);
    assert!(w.obj(near).unwrap().health < healthy);
    assert_eq!(w.obj(far).unwrap().health, healthy);
    order(&mut w, PLAYER, singer, ClickOn::Cell(mid(SIZE, 0, 6)));
    testkit::run(&mut w, 100);
    assert!(w.obj(singer).unwrap().pos.y > start.y);
}

// spec: S-0306 claim 22, S-0307 claim 11 (a wall-damaging shell
// can be ordered through any of the three wall types, but hits the wall).
#[test]
fn all_three_walls_take_the_shell_before_the_unit_behind_them() {
    let base = arena();
    let target = mid(SIZE, 4, 0);
    let cover = mid(SIZE, 2, 0);
    for wall in ["WALLKI", "WALLVC", "WALLME"] {
        let mut w = base.clone();
        let kind = rules::overlays().iter().position(|v| v == wall).unwrap();
        w.cells.grid.get_mut(cover).unwrap().overlay = kind as u8;
        let a = spawn(&mut w, Kind::Vehicle, "KIRIVET", 0, mid(SIZE, 0, 0), 16384);
        let b = spawn(&mut w, Kind::Vehicle, "KIHAUL", 1, target, 32768);
        let before = w.obj(b).unwrap().health;
        let on = ClickOn::Object(b);
        assert!(targeting::attack_cursor_in_range(&w, &[a], on), "{wall}");
        order(&mut w, PLAYER, a, on);
        let burst = (0..35).find_map(|_| {
            w.effects.clear();
            tick::step(&mut w);
            w.effects.iter().find_map(|e| match e {
                Effect::Detonation { pos, .. } => Some(pos.cell()),
                _ => None,
            })
        });
        assert_eq!(burst, Some(cover), "{wall}");
        assert_eq!(w.obj(b).unwrap().health, before, "{wall}");
    }
}

// spec: S-0106 F1 (two successive ramp tiles), S-0306 claims 14 to 20
#[test]
fn ground_fire_clears_two_ramps_in_both_directions() {
    let base = arena();
    let r = base.rules();
    for m in mounts(r) {
        let wr = r.combat.weapon(m.weapon);
        if m.air_only() || wr.area_fire || matches!(wr.name.as_str(), "HoundBite" | "ChoirHymn") {
            continue;
        }
        // Cover the transition from cruise to direct pitch, close shots
        // from the Skiff's low bow, and an artillery shot at maximum range.
        let distances: &[i32] = match wr.name.as_str() {
            "SlagMortar" | "SwiftDart" => &[3],
            "SkiffBolt" => &[2, 3, 4],
            "ThornBurst" => &[2, 4],
            "DreadShell" => &[14, 15],
            "AnvilTwin" | "TowerBolt" => &[4, 5],
            _ => &[m.distance(r).min(4)],
        };
        for &d in distances {
            for dir in [-1, 1] {
                for uphill in [false, true] {
                    let mut w = base.clone();
                    for x in -2..=d + 2 {
                        let section = x - (d - 1) / 2;
                        let rise = section.clamp(0, 2);
                        let ramp = (0..2).contains(&section);
                        let cell = w.cells.grid.get_mut(mid(SIZE, dir * x, 0)).unwrap();
                        cell.level = if uphill {
                            rise
                        } else {
                            2 - rise - i32::from(ramp)
                        } as i8;
                        cell.slope = if !ramp {
                            0
                        } else if uphill == (dir > 0) {
                            1
                        } else {
                            3
                        };
                        cell.tile = i32::from(cell.slope);
                    }
                    let b = m.enemy(&mut w, dir * d, 0, false);
                    let a = m.place(&mut w);
                    first_hit(&mut w, m, a, b, true);
                }
            }
        }
    }
}

// spec: S-0410 claim 12 table C1 and S-0513 claim 8 (kind numbers
// select the radar offer and the launch weapon under the default quirk).
#[test]
fn every_superweapon_occupies_its_radar_slot() {
    let w = arena();
    let mut active = Vec::new();
    for (i, sw) in w.rules().superweapons.types.iter().enumerate() {
        if let Some(kind) = sw.kind {
            assert_eq!(kind.number() as usize, i, "{}", sw.name);
            active.push(&sw.name);
        } else {
            assert!(
                sw.action.is_none() && sw.weapon.is_none() && sw.sidebar_image.is_none(),
                "{}",
                sw.name
            );
            assert!(
                !w.rules()
                    .superweapons
                    .building_sw
                    .iter()
                    .flatten()
                    .any(|&slot| slot == Some(i as u32)),
                "{}",
                sw.name
            );
        }
    }
    assert_eq!(active.len(), 6, "{active:?}");
}

// spec: S-0004, S-0214, S-0301, S-0308. Play the example on the
// imported Free Pack. Amber sorts before existing weapon names.
#[test]
fn user_rules_disarm_one_type_and_arm_a_variant_alongside_the_original() {
    let patch = include_str!("../../../data/synthetic/user-rules/free-pack.jsonc");
    let mut files = glasnost_convert::user_rules::RuleFiles::default();
    files.push("patch", patch.into()).unwrap();
    let mut w = support::arena(rules_with(&files));
    let r = w.rules_arc();
    let a = spawn(&mut w, Kind::Infantry, "MEARC", 0, mid(SIZE, 0, 0), 16384);
    let b = spawn(&mut w, Kind::Vehicle, "KIHAUL", 1, mid(SIZE, 4, 0), 32768);
    assert_eq!(weapon::slot_weapon(&w, a, 0), None);
    assert_ne!(
        targeting::action(&w, PLAYER, a, ClickOn::Object(b), Default::default()),
        Action::Attack
    );
    for _ in 0..120 {
        w.effects.clear();
        tick::step(&mut w);
        assert!(
            !w.effects
                .iter()
                .any(|e| matches!(e, Effect::Shot { firer, .. } if *firer == a))
        );
    }

    let hit = |base: &World, unit: &str, name: &str| {
        let r = base.rules();
        let m = mounts(r)
            .into_iter()
            .find(|m| m.unit == unit && m.slot == Some(0))
            .unwrap();
        assert_eq!(r.combat.weapon(m.weapon).name, name);
        let mut game = base.clone();
        let a = m.place(&mut game);
        let b = m.enemy(&mut game, m.distance(r), 0, false);
        first_hit(&mut game, m, a, b, true);
    };
    let armed = support::arena(r);
    hit(&armed, "MESKIFF", "SkiffBolt");
    hit(&armed, "LANTERN", "Amber");
    hit(&armed, "MEWARD", "PulseRifle");

    files
        .push(
            "restore",
            r#"{"schema":1,"mode":"patch","sim":{
        "infantry":{"MEARC":{"primary":"ArcTube"}},
        "weapons":{"Amber":{"damage":91}}
    }}"#
            .into(),
        )
        .unwrap();
    let again = support::arena(rules_with(&files));
    hit(&again, "MEARC", "ArcTube");
    assert_eq!(
        again
            .rules()
            .combat
            .weapons
            .iter()
            .find(|w| w.name == "Amber")
            .unwrap()
            .damage,
        91
    );
}
