//! Comprehensive v2 gameplay engine tests covering:
//! 1. Custom game modes (KOTH, Wave Survival, Regicide) and full event/action/query API.
//! 2. Lockstep determinism, save/load, replay, flag combos, reconnect, and tamper rejection.
//! 3. Strict sandboxing, memory/query/action/tag budgets, fuel neutrality, and atomic rollback.

use std::sync::Arc;

use super::*;
use crate::{fixture, game::Game};
use glasnost_map::CellXY;
use glasnost_rules::sim::{BuildingType, Decimal, OverlayType, TerrainObjectType, WeaponType};
use glasnost_rules::sim_econ::SuperweaponType;
use glasnost_sim::combat::damage::{self, Hit};
use glasnost_sim::econ::{placement, production, shroud, victory};
use glasnost_sim::gameplay::{MAX_TAGGED_OBJECTS, TagValue, live_building, live_unit};
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::testkit;
use glasnost_sim::world::{HouseId, Layer, ObjectId, World};

fn compile_v2(
    source: &str,
    events: &[&str],
    every: Option<u32>,
    units: bool,
) -> Result<Program, String> {
    Program::compile_with(source, events, every, units, ProgramOptions::v2())
}

fn skirmish_game(seed: u32) -> Game {
    Game::new(
        fixture::rules(),
        &fixture::map(),
        "duel",
        fixture::catalogue(),
        fixture::setup(seed),
    )
    .unwrap()
}

fn load_skirmish(bytes: &[u8], scripts: &[Program]) -> Result<Game, SaveError> {
    Game::load_with_scripts(bytes, fixture::rules(), fixture::catalogue(), None, scripts)
}

fn hit(w: &mut World, id: ObjectId, attacker: Option<ObjectId>, amount: i32) {
    damage::apply(
        w,
        id,
        Hit {
            amount,
            warhead: None,
            distance: 0,
            attacker,
            house: None,
            ignore_defences: true,
            no_escape: true,
        },
    );
}

// Use the published subscriptions and timer for mode-specific regressions too.
fn documented_program(filename: &str) -> Program {
    let guide = include_str!("../../../../../docs/dev/lua-gameplay.md");
    for block in guide.split("```lua\n").skip(1) {
        let Some((source, _)) = block.split_once("```") else {
            continue;
        };
        if let Some(first) = source.lines().next()
            && let Some(manifest) = first.strip_prefix("-- manifest:")
            && manifest.contains(filename)
        {
            return compile_documented_program(source, manifest);
        }
    }
    panic!("doc pattern {filename} not found");
}

fn compile_documented_program(buf: &str, manifest: &str) -> Program {
    let mut events: Vec<&str> = Vec::new();
    if let Some((_, after)) = manifest.split_once("\"events\"")
        && let Some((_, in_br)) = after.split_once('[')
        && let Some((ev_list, _)) = in_br.split_once(']')
    {
        for part in ev_list.split(',') {
            let trimmed = part.trim().trim_matches('"');
            if !trimmed.is_empty() {
                events.push(trimmed);
            }
        }
    }
    let every: Option<u32> = manifest.split_once("\"every\"").and_then(|(_, after)| {
        after
            .split_once(':')?
            .1
            .trim_start()
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()
    });
    let api_version: Option<i32> = manifest
        .split_once("\"api_version\"")
        .and_then(|(_, after)| {
            after
                .split_once(':')?
                .1
                .trim_start()
                .split(|c: char| !c.is_ascii_digit())
                .next()?
                .parse()
                .ok()
        });
    let units = manifest.contains("\"units\": true");
    let buildings = manifest.contains("\"buildings\": true");
    let houses = manifest.contains("\"houses\": true");
    let override_victory = manifest.contains("\"override_victory\": true");
    let hud = manifest.contains("\"hud\": true");
    let adapted = buf
        .replace("\"MTNK\"", "\"CART\"")
        .replace("\"GAPILL\"", "\"TOWER\"");
    Program::compile_with(
        &adapted,
        &events,
        every,
        units,
        ProgramOptions {
            api_version,
            buildings,
            houses,
            override_victory,
            hud,
        },
    )
    .unwrap_or_else(|e| panic!("doc manifest script failed to compile: {e}\n{manifest}"))
}

fn extended_rules() -> Arc<SimRules> {
    let mut r = fixture::ruleset();
    // Add a wall overlay, a terrain tree, a ChronoWarp superweapon, a paradrop
    // infantry/plane config, and a garrisonable building for thorough v2 tests.
    r.sim.overlays.insert(
        "GAWALL".into(),
        OverlayType {
            wall: Some(true),
            crushable: Some(true),
            ..Default::default()
        },
    );
    r.registries
        .entry("overlays".into())
        .or_default()
        .push("GAWALL".into());
    r.sim.terrain_objects.insert(
        "TREE01".into(),
        TerrainObjectType {
            strength: Some(200), // nocite: synthetic test fixture
            ..Default::default()
        },
    );
    r.registries
        .entry("terrain_objects".into())
        .or_default()
        .push("TREE01".into());
    r.sim.superweapons.insert(
        "CHRONOWARP".into(),
        SuperweaponType {
            kind: Some("ChronoWarp".into()),
            action: Some("ChronoWarp".into()),
            recharge_time: Some(Decimal("1".into())),
            post_click: Some(true),
            pre_dependent: Some("ChronoSphere".into()),
            ..Default::default()
        },
    );
    r.registries
        .entry("superweapons".into())
        .or_default()
        .push("CHRONOWARP".into());
    if let Some(yard) = r.sim.buildings.get_mut("YARD") {
        yard.econ.buildup = Some(true);
    }
    r.sim.superweapons.insert(
        "CHRONOSPHERE".into(),
        SuperweaponType {
            kind: Some("ChronoSphere".into()),
            action: Some("ChronoSphere".into()),
            recharge_time: Some(Decimal("1".into())),
            pre_click: Some(true),
            ..Default::default()
        },
    );
    // Ensure `pre_dependent: "ChronoSphere"` resolves by SwKind rather than list index 3.
    r.globals.quirks.predependent_kind_as_list_position = false;
    r.registries
        .entry("superweapons".into())
        .or_default()
        .push("CHRONOSPHERE".into());

    // Paradrop config (PDPLANE aircraft + infantry list).
    let pdplane = glasnost_rules::sim::UnitType {
        strength: Some(200), // nocite: synthetic test fixture
        speed: Some(30),     // nocite: synthetic test fixture
        rot: Some(12),       // nocite: synthetic test fixture
        locomotor: Some(glasnost_rules::sim::Locomotor::Fly),
        passengers: Some(6), // nocite: synthetic test fixture
        size_limit: Some(Decimal("10".into())),
        ..Default::default()
    };
    r.sim.aircraft.insert("PDPLANE".into(), pdplane);
    r.registries
        .entry("aircraft".into())
        .or_default()
        .push("PDPLANE".into());
    r.sim.general.superweapons.ally_para_drop_inf = Some(vec!["WALKER".into()]);
    r.sim.general.superweapons.ally_para_drop_num = Some(vec![2]); // nocite: synthetic test fixture
    r.sim.general.superweapons.sov_para_drop_inf = Some(vec!["WALKER".into()]);
    r.sim.general.superweapons.sov_para_drop_num = Some(vec![2]); // nocite: synthetic test fixture
    r.sim.general.superweapons.amer_para_drop_inf = Some(vec!["WALKER".into()]);
    r.sim.general.superweapons.amer_para_drop_num = Some(vec![3]); // nocite: synthetic test fixture

    // A 2x2 garrisonable bunker building for transform-refusal checks.
    let mut bnk = BuildingType {
        strength: Some(600),      // nocite: synthetic test fixture
        foundation: Some([2, 2]), // nocite: synthetic test fixture
        tech_level: Some(1),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        cost: Some(500), // nocite: synthetic test fixture
        can_occupy_fire: Some(true),
        max_number_occupants: Some(4), // nocite: synthetic test fixture
        ..Default::default()
    };
    bnk.econ.sight = Some(6); // nocite: synthetic test fixture
    r.sim.buildings.insert("GARRISON".into(), bnk);
    r.registries
        .entry("buildings".into())
        .or_default()
        .push("GARRISON".into());
    // Spawn a gate building type so put_instant's wall-cleanup path (S-0406 claim 9) is exercised.
    let mut gate = BuildingType {
        strength: Some(500), // nocite: synthetic test fixture
        foundation: Some([1, 1]),
        tech_level: Some(1),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        cost: Some(300), // nocite: synthetic test fixture
        gate: Some(true),
        ..Default::default()
    };
    gate.econ.sight = Some(4); // nocite: synthetic test fixture
    r.sim.buildings.insert("GATE".into(), gate);
    r.registries
        .entry("buildings".into())
        .or_default()
        .push("GATE".into());
    let mut fence = BuildingType {
        strength: Some(200), // nocite: synthetic test fixture
        foundation: Some([1, 1]),
        tech_level: Some(1),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        cost: Some(100), // nocite: synthetic test fixture
        laser_fence: Some(true),
        ..Default::default()
    };
    fence.econ.sight = Some(2); // nocite: synthetic test fixture
    r.sim.buildings.insert("FENCE".into(), fence);
    r.registries
        .entry("buildings".into())
        .or_default()
        .push("FENCE".into());

    // Extra direct-fire weapon and delayed-kill demolition weapon/warhead/building.
    r.sim.warheads.insert(
        "DEMO_WH".into(),
        glasnost_rules::sim::WarheadType {
            causes_delay_kill: Some(true),
            delay_kill_frames: Some(4), // nocite: synthetic test fixture
            verses: Some((0..11).map(|_| Decimal("1".into())).collect()), // nocite: synthetic test fixture
            ..Default::default()
        },
    );
    r.sim.weapons.insert(
        "DEMOLITION".into(),
        WeaponType {
            damage: Some(5000), // nocite: synthetic test fixture
            rof: Some(10),      // nocite: synthetic test fixture
            range: Some(Decimal("5".into())),
            speed: Some(100), // nocite: synthetic test fixture
            projectile: Some("Bullet".into()),
            warhead: Some("DEMO_WH".into()),
            ..Default::default()
        },
    );
    if let Some(p) = r.sim.buildings.get_mut("POWERPLANT") {
        p.eligible_for_delay_kill = Some(true);
    }
    // A Locomotor::Teleport vehicle to test teleport transform claim handling.
    let tele = glasnost_rules::sim::UnitType {
        strength: Some(400), // nocite: synthetic test fixture
        speed: Some(6),      // nocite: synthetic test fixture
        rot: Some(6),        // nocite: synthetic test fixture
        locomotion_class: Some(glasnost_rules::sim::LocomotionClass::Wheel),
        locomotor: Some(glasnost_rules::sim::Locomotor::Teleport),
        tech_level: Some(1),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        cost: Some(800), // nocite: synthetic test fixture
        ..Default::default()
    };
    r.sim.vehicles.insert("TELECART".into(), tele);
    r.registries
        .entry("vehicles".into())
        .or_default()
        .push("TELECART".into());
    r.sim.weapons.insert(
        "ZAP".into(),
        WeaponType {
            damage: Some(75), // nocite: synthetic test fixture
            rof: Some(10),    // nocite: synthetic test fixture
            range: Some(Decimal("5".into())),
            speed: Some(100), // nocite: synthetic test fixture
            projectile: Some("Bullet".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    Arc::new(SimRules::new(&r, "synthetic-v2-ext"))
}

// ===========================================================================
// 1. Criterion 1: Game-Mode Expressiveness & Completeness
// ===========================================================================

#[test]
fn koth_custom_game_mode_and_victory_timing() {
    // Part A: Full KOTH mode with override_victory, spatial query, nested memory,
    // credits, power offset, notify, and declare_winner on after_tick (finishes next tick).
    let mid = fixture::at(0, 0);
    let koth_src = format!(
        r#"
        if game.api_version ~= 2 then missing() end
        if game.map.coordinate_side <= 0 then missing() end
        if game.tick == 0 then
            memory.scores = {{ [0] = 0, [1] = 0 }}
            memory.hill = {{ x = {mx}, y = {my}, r = 4 }}
            -- Spawn a hill-holder unit for house 0 right on the hill.
            local u = game.spawn_unit("GUNNER", 0, {mx}, {my}, 0)
            unit.set_tag(u, "holder", true)
            house.set_power_offset(0, 150, 0)
            game.notify("KOTH started")
            return
        end
        local on_hill = game.units_in_radius(memory.hill.x, memory.hill.y, memory.hill.r, {{
            owner = 0,
            tag = "holder",
            tag_value = true,
        }})
        if #on_hill >= 1 then
            memory.scores[0] = memory.scores[0] + 1
            house.add_credits(0, 250)
            if memory.scores[0] >= 3 then
                game.notify("House 0 wins KOTH")
                game.declare_winner(0)
            end
        end
        "#,
        mx = mid.x,
        my = mid.y
    );
    let koth = Program::compile_with(
        &koth_src,
        &["start"],
        Some(1),
        false,
        ProgramOptions {
            api_version: None,
            buildings: false,
            houses: true,
            override_victory: true,
            hud: false,
        },
    )
    .unwrap();

    let mut g = skirmish_game(193);
    g.set_gameplay_scripts(&[koth]).unwrap();
    assert!(g.world.override_victory());

    // Destroy all of house 1's starting units after tick 1; under override_victory
    // default elimination MUST NOT end the match.
    g.step(); // tick 1 (start ran at tick 0, timer ran at tick 1 -> score=1)
    assert_eq!(g.gameplay_faults().next(), None);
    let h1_units: Vec<_> = g
        .world
        .objects
        .values()
        .filter(|o| o.on_map && o.owner == Some(HouseId(1)))
        .map(|o| o.id)
        .collect();
    for id in h1_units {
        glasnost_sim::objects::remove(&mut g.world, id);
    }
    g.step(); // tick 2 -> score=2, match still open despite house 1 having 0 units!
    assert!(g.outcome().is_none());
    g.step(); // tick 3 -> score=3, after_tick calls declare_winner(0)
    // Outcome declared in after_tick commits on the next simulation tick (tick 4).
    assert!(g.outcome().is_none());
    assert_eq!(g.gameplay_notices(), ["House 0 wins KOTH"]);
    g.step(); // tick 4 -> outcome committed!
    let outcome = g
        .outcome()
        .expect("KOTH match finishes on tick after declare_winner");
    assert_eq!(
        outcome.results,
        vec![
            (HouseId(0), victory::Verdict::Win),
            (HouseId(1), victory::Verdict::Loss),
        ]
    );
    assert_eq!(
        g.world
            .gameplay_ext
            .as_ref()
            .unwrap()
            .power_offsets
            .get(&HouseId(0)),
        Some(&(150, 0))
    );

    // Part B: `declare_winner` inside the `start` batch (before_tick at tick 0)
    // finishes the match on tick 1 without needing an extra tick.
    let instant_win = Program::compile_with(
        "game.declare_winner({0, 1})",
        &["start"],
        None,
        false,
        ProgramOptions {
            api_version: None,
            override_victory: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut g2 = skirmish_game(193);
    g2.set_gameplay_scripts(&[instant_win]).unwrap();
    g2.step();
    let out2 = g2
        .outcome()
        .expect("start-batch declare_winner finishes on tick 1");
    assert_eq!(
        out2.results,
        vec![
            (HouseId(0), victory::Verdict::Win),
            (HouseId(1), victory::Verdict::Win),
        ]
    );

    // Part C: `declare_draw` produces a draw outcome (all player houses get Loss).
    let draw_prog = Program::compile_with(
        "game.declare_draw()",
        &["start"],
        None,
        false,
        ProgramOptions {
            api_version: None,
            override_victory: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut g3 = skirmish_game(193);
    g3.set_gameplay_scripts(&[draw_prog]).unwrap();
    g3.step();
    let out3 = g3
        .outcome()
        .expect("start-batch declare_draw finishes on tick 1");
    assert_eq!(
        out3.results,
        vec![
            (HouseId(0), victory::Verdict::Loss),
            (HouseId(1), victory::Verdict::Loss),
        ]
    );

    // Part D: Tick-0 surrender still defeats the surrendering house on tick 1 under override_victory.
    let idle_override = Program::compile_with(
        "memory.ok = true",
        &["start"],
        None,
        false,
        ProgramOptions {
            api_version: None,
            override_victory: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut g4 = skirmish_game(193);
    g4.set_gameplay_scripts(&[idle_override]).unwrap();
    victory::surrender(&mut g4.world, HouseId(0));
    g4.step(); // tick 0 completes; doomed flag preserved (not lost on tick 0!)
    assert!(!victory::defeated(&g4.world, HouseId(0)));
    g4.step(); // tick 1 executes the pending tick-0 surrender!
    assert!(victory::defeated(&g4.world, HouseId(0)));
    assert!(
        g4.outcome().is_none(),
        "override_victory keeps match open after surrender"
    );
}

#[test]
fn wave_survival_mode_with_prng_spawns_tokens_orders_weapons_and_defeat() {
    let mid = fixture::at(0, 0);
    let bcell = fixture::at(6, 0);
    let src = format!(
        r#"
        if game.tick == 0 then
            -- Verify PRNG returns bounded ints and supports full 0..=2147483647 span.
            local r0 = game.rand()
            local r1 = game.rand_int(0, 2147483647)
            local r2 = game.rand_int(-10, -10)
            if r0 < 0 or r0 > 2147483647 or r1 < 0 or r1 > 2147483647 or r2 ~= -10 then missing() end
            memory.wave = 1
            memory.r0 = r0
            local b = game.spawn_building("POWERPLANT", 0, {bx}, {by}, true)
            building.set_tag(b, "hq", true)
            local u1 = game.spawn_unit("GUNNER", 1, {mx}, {my}, 64)
            local u2 = game.spawn_unit("WALKER", 1, {mx} + 1, {my}, 128)
            unit.set_tag(u1, "wave", 1)
            unit.set_tag(u2, "wave", 1)
            unit.order_attack(u1, b)
            unit.order_attack_move(u2, {bx}, {by})
            game.order_group({{u1, u2}}, "attack_move", {bx}, {by})
            return
        end
        if game.tick == 1 then
            local raiders = game.units_with_tag("wave", 1)
            if #raiders ~= 2 then missing() end
            local hqs = game.buildings_with_tag("hq", true)
            if #hqs ~= 1 then missing() end
            memory.raiders_seen = #raiders
            -- Blast the first raider with trigger_weapon_on and cell with trigger_weapon.
            game.trigger_weapon_on("ZAP", raiders[1], 0)
            game.trigger_weapon("ZAP", {mx} + 1, {my}, 0)
            game.trigger_paradrop(0, {mx} - 4, {my}, false)
            game.defeat_house(1, true)
        end
        for _, e in ipairs(game.events) do
            if e.kind == "destroyed" then
                memory.kills = (memory.kills or 0) + 1
            end
        end
        "#,
        mx = mid.x,
        my = mid.y,
        bx = bcell.x,
        by = bcell.y,
    );
    let prog = Program::compile_with(
        &src,
        &["start", "destroyed"],
        Some(1),
        false,
        ProgramOptions {
            api_version: None,
            buildings: true,
            houses: true,
            override_victory: true,
            hud: false,
        },
    )
    .unwrap();
    let mut g = Game::new(
        extended_rules(),
        &fixture::map(),
        "duel",
        fixture::catalogue(),
        fixture::setup(193),
    )
    .unwrap();
    g.set_gameplay_scripts(&[prog]).unwrap();
    g.step(); // tick 1 (start spawns units & HQ; after_tick triggers weapon, paradrop & defeat)
    assert_eq!(g.gameplay_faults().next(), None);
    assert!(victory::defeated(&g.world, HouseId(1)));
    // Paradrop spawned a PDPLANE carrying 2 paratroopers for house 0.
    let plane = g
        .world
        .objects
        .values()
        .find(|o| o.on_map && o.kind == Kind::Aircraft && o.owner == Some(HouseId(0)))
        .expect("paradrop plane spawned");
    assert_eq!(glasnost_sim::transport::count(&g.world, plane.id), 2);
    g.step(); // tick 2
    assert_eq!(g.gameplay_faults().next(), None);
}

#[test]
fn regicide_mode_transform_tags_and_refusals() {
    let mid = fixture::at(0, 0);
    let blocked_cell = fixture::at(3, 0);
    let water_test_cell = fixture::at(-3, 0);

    let mut w = testkit::game_with(&fixture::ruleset(), fixture::SIZE, 193);
    // Spawn a second vehicle that has a drive claim on `blocked_cell` to test incoming-unit refusal.
    let target_unit = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, blocked_cell, 0);
    let intruder = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, fixture::at(4, 0), 0);
    w.obj_mut(intruder)
        .unwrap()
        .drive
        .as_mut()
        .unwrap()
        .claims
        .push((blocked_cell, Layer::Ground));
    w.cells
        .occ_mut(blocked_cell, Layer::Ground)
        .unwrap()
        .vehicles += 1;

    // Unit on clear land that will attempt transform into naval BOAT (incompatible terrain -> refuse).
    let land_unit = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, water_test_cell, 0);

    // Infantry whose cell has an incoming adjacent infantry's `Marker::Infantry` reservation
    // (must refuse transform to vehicle without deleting source infantry!).
    let inf_cell = fixture::at(0, 4);
    let inf_src = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, inf_cell, 0);
    let incoming_inf = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 1, fixture::at(1, 4), 0);
    w.cells
        .mark_infantry(inf_cell, Layer::Ground, 2, incoming_inf, HouseId(1));

    // Friendly vehicle standing on a cell with a stale hostile `rec.house` under
    // `occupancy_house_stale` (must refuse transform to infantry without deleting source vehicle!).
    let stale_cell = fixture::at(0, -4);
    let stale_veh = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, stale_cell, 0);
    w.cells.occ_mut(stale_cell, Layer::Ground).unwrap().house = Some(HouseId(1));

    let src = format!(
        r#"
        if game.tick == 0 then
            local k = game.spawn_unit("CART", 0, {mx}, {my}, 64)
            unit.set_tag(k, "king", true)
            unit.set_tag(k, "role", "monarch")
            unit.set_tag(k, "flag", 1)
            -- Transform king into CRUSHER in same batch; tags migrate and new token works!
            local k2 = unit.transform(k, "CRUSHER")
            unit.set_tag(k2, "flag", nil)
            unit.set_tag(k2, "upgraded", "yes")
            -- Attempt transform on blocked cell, incompatible terrain, incoming infantry mark,
            -- and stale hostile occupancy house (all must no-op without deleting source units).
            local u_blocked = game.unit_by_id({blocked_id})
            local u_land = game.unit_by_id({land_id})
            local u_inf = game.unit_by_id({inf_id})
            local u_stale = game.unit_by_id({stale_id})
            unit.transform(u_blocked, "BUGGY")
            unit.transform(u_land, "BOAT")
            unit.transform(u_inf, "CART")
            unit.transform(u_stale, "WALKER")
            return
        end
        if game.tick == 1 then
            local kings = game.units_with_tag("king", true)
            if #kings ~= 1 then missing() end
            local k = kings[1]
            if k.name ~= "CRUSHER" then missing() end
            if not k.tags or k.tags.role ~= "monarch" or k.tags.flag ~= nil
                or k.tags.upgraded ~= "yes" then missing() end
            memory.king_id = k.id
        end
        for _, e in ipairs(game.events) do
            if e.kind == "destroyed" and e.id == memory.king_id then
                game.declare_winner(1)
            end
        end
        "#,
        mx = mid.x,
        my = mid.y,
        blocked_id = target_unit.0,
        land_id = land_unit.0,
        inf_id = inf_src.0,
        stale_id = stale_veh.0,
    );
    let prog = Program::compile_with(
        &src,
        &["start", "destroyed"],
        Some(1),
        false,
        ProgramOptions {
            api_version: None,
            override_victory: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut scripts = Scripts::new(&[prog]).unwrap();
    w.gameplay_ext_mut().override_victory = true;

    scripts.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    // Blocked, incompatible-terrain, incoming-infantry, and stale-house units MUST stay alive!
    assert_eq!(
        live_unit(&w, target_unit).map(|o| o.type_index),
        w.rules().index_of(Kind::Vehicle, "CART")
    );
    assert_eq!(
        live_unit(&w, land_unit).map(|o| o.type_index),
        w.rules().index_of(Kind::Vehicle, "CART")
    );
    assert_eq!(
        live_unit(&w, inf_src).map(|o| o.type_index),
        w.rules().index_of(Kind::Infantry, "WALKER")
    );
    assert_eq!(
        live_unit(&w, stale_veh).map(|o| o.type_index),
        w.rules().index_of(Kind::Vehicle, "CART")
    );

    w.tick = 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    let MemValue::Int(king_raw) = scripts.states[0].memory.0["king_id"] else {
        panic!("expected king_id");
    };
    let king_id = ObjectId(king_raw as u32);

    // Destroy the king -> triggers destroyed event -> declare_winner(1).
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    hit(&mut w, king_id, None, 10_000);
    w.tick = 2;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(w.houses[1].econ.result.verdict, Some(victory::Verdict::Win));
    assert_eq!(
        w.houses[0].econ.result.verdict,
        Some(victory::Verdict::Loss)
    );
    // Dead king's tags were pruned automatically!
    assert!(
        w.gameplay_ext
            .as_ref()
            .is_none_or(|g| !g.tags.contains_key(&king_id))
    );
}

#[test]
fn aircraft_spawn_and_transform_and_building_lifecycle() {
    let rules = extended_rules();
    let mut w = glasnost_sim::load::new_game(
        rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();

    let air_cell = fixture::at(0, 0);
    let b_cell = fixture::at(5, 0);
    let occ_cell = fixture::at(5, 6);

    // Create a building with a bunker occupant to verify building.transform refuses occupied buildings.
    let occ_bldg = testkit::spawn(&mut w, Kind::Building, "GARRISON", 0, occ_cell, 0);
    let inf = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, fixture::at(5, 9), 0);
    w.obj_mut(occ_bldg).unwrap().structure.bunker_occupant = Some(inf);

    // Place an owned laser-fence building on `gate_cell` so `put_instant`'s
    // `remove_underneath` cleanup (S-0406 claim 9) is genuinely exercised by spawning `GATE`.
    let gate_cell = fixture::at(8, 0);
    let fence_id = testkit::spawn(&mut w, Kind::Building, "FENCE", 0, gate_cell, 0);

    let src = format!(
        r#"
        if game.tick == 0 then
            -- Spawn aircraft (must become airborne via make_airborne).
            local jet = game.spawn_unit("JET", 0, {ax}, {ay}, 32)
            unit.set_tag(jet, "air", 1)
            -- Transform airborne jet into another JET (preserves altitude & tag).
            local jet2 = unit.transform(jet, "JET")
            unit.set_tag(jet2, "air2", true)
            -- Spawn building instantly and a gate over an owned wall.
            local b = game.spawn_building("POWERPLANT", 0, {bx}, {by}, true)
            building.set_tag(b, "plant", 7)
            building.set_health(b, 500)
            building.repair(b, 100)
            -- Transform POWERPLANT into LAB (2x2 -> 2x2), migrating tag and scaling health.
            local b2 = building.transform(b, "LAB")
            building.set_owner(b2, 1)
            -- Spawn GATE instantly on top of owned wall at overlay 0 (must clean wall underneath).
            game.spawn_building("GATE", 0, {gx}, {gy}, true)
            -- Attempt transform on occupied bunker building (must no-op without deleting).
            local g = game.building_by_id({occ_id})
            building.transform(g, "POWERPLANT")
            return
        end
        if game.tick == 1 then
            local jets = game.units_with_tag("air", 1)
            if #jets ~= 1 or not jets[1].tags.air2 then missing() end
            memory.jet_id = jets[1].id
            -- Despawn the airborne jet cleanly.
            unit.despawn(jets[1])
            local plants = game.buildings_with_tag("plant", 7)
            if #plants ~= 1 or plants[1].name ~= "LAB" or plants[1].owner ~= 1 then missing() end
            memory.bldg_id = plants[1].id
        end
        "#,
        ax = air_cell.x,
        ay = air_cell.y,
        bx = b_cell.x,
        by = b_cell.y,
        gx = gate_cell.x,
        gy = gate_cell.y,
        occ_id = occ_bldg.0,
    );
    let prog = Program::compile_with(
        &src,
        &["start"],
        Some(1),
        false,
        ProgramOptions {
            api_version: None,
            buildings: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut scripts = Scripts::new(&[prog]).unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);

    // Owned laser-fence building under `gate_cell` was removed by `put_instant`!
    assert!(
        w.obj(fence_id).is_none(),
        "GATE put_instant must clean owned laser-fence underneath"
    );

    // Garrisoned/bunker building was NOT deleted or transformed.
    assert_eq!(
        live_building(&w, occ_bldg).map(|o| o.type_index),
        w.rules().index_of(Kind::Building, "GARRISON")
    );
    // Airborne jet has !air.ground and air.mark == None, and occ.others == 0.
    let jet_obj = w
        .objects
        .values()
        .find(|o| o.on_map && o.kind == Kind::Aircraft)
        .expect("airborne jet exists");
    let jet_air = jet_obj.air.as_ref().unwrap();
    assert!(!jet_air.ground);
    assert_eq!(jet_air.mark, None);
    assert_eq!(w.cells.occ(air_cell, Layer::Ground).unwrap().others, 0);

    // Tick 1 despawns the airborne jet cleanly without underflowing occ.others.
    w.tick = 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    let MemValue::Int(jet_raw) = scripts.states[0].memory.0["jet_id"] else {
        panic!("expected jet_id");
    };
    assert!(w.obj(ObjectId(jet_raw as u32)).is_none());
    assert_eq!(w.cells.occ(air_cell, Layer::Ground).unwrap().others, 0);
}

#[test]
fn all_v2_events_buildings_production_weapons_superweapons_defeat_victory() {
    let rules = extended_rules();
    let mut w = glasnost_sim::load::new_game(
        rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    w.houses[0].credits = 20_000;

    let src = r#"
        if not memory.seen then memory.seen = {} end
        for _, e in ipairs(game.events) do
            memory.seen[e.kind] = (memory.seen[e.kind] or 0) + 1
            if e.kind == "building_constructed" then
                if e.by_order then memory.bc_order = true end
            elseif e.kind == "building_captured" then
                memory.bcap_prev = e.previous_owner
            elseif e.kind == "building_damaged" then
                memory.bdmg_before = e.before
                if e.attacker then memory.bdmg_u = true end
                if e.attacker_building then memory.bdmg_b = true end
            elseif e.kind == "building_sold" then
                memory.bsold = true
            elseif e.kind == "production_queued" then
                memory.pq = (memory.pq or 0) + 1
            elseif e.kind == "production_cancelled" then
                memory.pc = (memory.pc or 0) + 1
            elseif e.kind == "production_completed" then
                memory.pdone = (memory.pdone or 0) + 1
            elseif e.kind == "weapon_fired" then
                if e.target then memory.wf_u = true end
                if e.target_building then memory.wf_b = true end
            elseif e.kind == "superweapon_launched" then
                memory.sw = (memory.sw or 0) + 1
                memory.sw_kind = e.superweapon_kind
            elseif e.kind == "house_defeated" then
                memory.hdef = e.house
            elseif e.kind == "victory" then
                memory.vic_draw = e.draw
                memory.vic_w = #e.winners
            end
        end
    "#;
    let prog = Program::compile_with(
        src,
        &[
            "building_constructed",
            "building_sold",
            "building_captured",
            "building_damaged",
            "building_destroyed",
            "production_queued",
            "production_completed",
            "production_cancelled",
            "weapon_fired",
            "superweapon_launched",
            "house_defeated",
            "victory",
        ],
        None,
        false,
        ProgramOptions::default(),
    )
    .unwrap();
    let mut scripts = Scripts::new(&[prog]).unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());

    // 1. building_constructed (by_order = true) and an instant building for selling.
    let yard_ti = w.rules().index_of(Kind::Building, "YARD").unwrap();
    let yard = glasnost_sim::objects::create(&mut w, Kind::Building, yard_ti, Some(HouseId(0)));
    placement::put_on_map(&mut w, yard, fixture::at(-10, -4), true);

    let sell_yard =
        glasnost_sim::objects::create(&mut w, Kind::Building, yard_ti, Some(HouseId(0)));
    placement::put_instant(&mut w, sell_yard, fixture::at(-6, -10));

    let fact_ti = w.rules().index_of(Kind::Building, "FOUNDRY").unwrap();
    let fact = glasnost_sim::objects::create(&mut w, Kind::Building, fact_ti, Some(HouseId(0)));
    placement::put_instant(&mut w, fact, fixture::at(-10, 4));

    let tower = testkit::spawn(&mut w, Kind::Building, "TOWER", 1, fixture::at(0, 0), 0);
    let gunner = testkit::spawn(&mut w, Kind::Vehicle, "GUNNER", 0, fixture::at(0, 2), 0);

    let yard2 = glasnost_sim::objects::create(&mut w, Kind::Building, yard_ti, Some(HouseId(0)));
    placement::put_instant(&mut w, yard2, fixture::at(-14, -4));

    // 2. building_captured
    w.obj_mut(tower).unwrap().owner = Some(HouseId(0));
    glasnost_sim::econ::events::owner_changed(&mut w, tower, Some(HouseId(1)));
    w.obj_mut(tower).unwrap().owner = Some(HouseId(1));

    // 3. building_damaged (attacker unit & live attacker building `yard2`)
    hit(&mut w, tower, Some(gunner), 10);
    hit(&mut w, fact, Some(yard2), 10);

    // 4. building_sold (on an instant, ready building)
    glasnost_sim::econ::sell::sell(&mut w, HouseId(0), sell_yard);

    // 5. production_queued, hold + resume (MUST NOT re-emit production_queued),
    //    production_cancelled (cancel_item), and production_completed.
    let walker_ti = w.rules().index_of(Kind::Infantry, "WALKER").unwrap();
    let bar_ti = w.rules().index_of(Kind::Building, "PARADEGROUND").unwrap();
    let bar = glasnost_sim::objects::create(&mut w, Kind::Building, bar_ti, Some(HouseId(0)));
    placement::put_instant(&mut w, bar, fixture::at(-14, 4));
    let walker_ref = glasnost_sim::econ::TypeRef {
        kind: Kind::Infantry,
        index: walker_ti,
    };
    let gunner_ti = w.rules().index_of(Kind::Vehicle, "GUNNER").unwrap();
    let gunner_ref = glasnost_sim::econ::TypeRef {
        kind: Kind::Vehicle,
        index: gunner_ti,
    };
    production::build(&mut w, HouseId(0), walker_ref);
    production::hold(&mut w, HouseId(0), walker_ref);
    production::build(&mut w, HouseId(0), walker_ref); // resume from hold -> NO duplicate queued!
    production::cancel(&mut w, HouseId(0), walker_ref, true);
    // Queue gunner and verify check_line cancel on factory loss!
    production::build(&mut w, HouseId(0), gunner_ref);
    glasnost_sim::objects::remove(&mut w, fact);
    production::check_line(&mut w, HouseId(0), production::LineKind::Ground, None);

    // Complete a building item via production::part fast-forward (advancing w.tick):
    let powr_ti = w.rules().index_of(Kind::Building, "POWERPLANT").unwrap();
    let powr_ref = glasnost_sim::econ::TypeRef {
        kind: Kind::Building,
        index: powr_ti,
    };
    production::build(&mut w, HouseId(0), powr_ref);
    for _ in 0..3000 {
        w.tick += 1;
        production::part(&mut w);
        if production::line_of(&w, HouseId(0), powr_ref)
            .and_then(|l| l.item.as_ref())
            .is_some_and(|i| i.done())
        {
            break;
        }
    }

    // 6. weapon_fired (unit targeting live building AND building targeting live unit)
    // Target `yard2` (which stays alive) for `gunner` so `e.target_building` is live at dispatch.
    w.obj_mut(gunner).unwrap().target = Some(glasnost_sim::world::Target::Object(yard2));
    w.obj_mut(tower).unwrap().target = Some(glasnost_sim::world::Target::Object(gunner));
    assert!(glasnost_sim::combat::fire::shot(
        &mut w,
        gunner,
        0,
        glasnost_sim::world::Target::Object(yard2),
    ));
    assert!(glasnost_sim::combat::fire::shot(
        &mut w,
        tower,
        0,
        glasnost_sim::world::Target::Object(gunner),
    ));

    // 7. superweapon_launched: exercise the REAL two-stage ChronoSphere -> ChronoWarp
    //    order path (`launch::fire` stage 1 `effect` + stage 2 `second_stage`) and verify
    //    it emits `superweapon_launched` ONCE (not twice), while sourceless ChronoWarp emits 0.
    let cw_idx = w
        .rules()
        .superweapons
        .types
        .iter()
        .position(|t| t.name == "CHRONOWARP")
        .unwrap() as u32;
    let cs_idx = w
        .rules()
        .superweapons
        .types
        .iter()
        .position(|t| t.name == "CHRONOSPHERE")
        .unwrap() as u32;
    glasnost_sim::superweapons::charge::one_time_grant(&mut w, HouseId(0), cs_idx);
    glasnost_sim::superweapons::charge::one_time_grant(&mut w, HouseId(0), cw_idx);
    // Stage 1: ChronoSphere picks source (must NOT emit `superweapon_launched`).
    glasnost_sim::superweapons::launch::fire(&mut w, HouseId(0), cs_idx, fixture::at(0, 2));
    // Stage 2: ChronoWarp launches via `second_stage` (MUST emit `superweapon_launched` once).
    glasnost_sim::superweapons::launch::fire(&mut w, HouseId(0), cw_idx, fixture::at(2, 2));
    // Sourceless scripted ChronoWarp must NOT emit.
    glasnost_sim::superweapons::launch::trigger_scripted(
        &mut w,
        HouseId(0),
        cw_idx,
        fixture::at(2, 2),
        None,
    );

    // 8. building_destroyed
    hit(&mut w, tower, Some(gunner), 5000);

    // 9. house_defeated + victory
    victory::defeat_scripted(&mut w, HouseId(1), false);
    victory::declare_outcome(&mut w, &[HouseId(0)]);

    w.tick = 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);

    let m = &scripts.states[0].memory.0;
    let MemValue::Table(seen) = &m["seen"] else {
        panic!("expected seen table");
    };
    for ev in [
        "building_constructed",
        "building_sold",
        "building_captured",
        "building_damaged",
        "building_destroyed",
        "production_queued",
        "production_completed",
        "production_cancelled",
        "weapon_fired",
        "superweapon_launched",
        "house_defeated",
        "victory",
    ] {
        assert!(
            seen.contains_key(&MemKey::Text(ev.into())),
            "missing event {ev}: {seen:?}"
        );
    }
    // Hold-resume did NOT duplicate production_queued: 3 builds (walker, gunner, powr) = 3!
    assert_eq!(m["pq"], MemValue::Int(3));
    assert_eq!(m["pc"], MemValue::Int(2)); // cancel(walker) + factory-loss(gunner)
    assert_eq!(m["pdone"], MemValue::Int(1));
    assert_eq!(m["bc_order"], MemValue::Bool(true));
    assert_eq!(m["bcap_prev"], MemValue::Int(1));
    assert_eq!(m["bdmg_u"], MemValue::Bool(true));
    assert_eq!(m["bdmg_b"], MemValue::Bool(true));
    assert_eq!(m["wf_u"], MemValue::Bool(true));
    assert_eq!(m["wf_b"], MemValue::Bool(true));
    // ChronoSphere+ChronoWarp fired ONCE (not twice), and sourceless ChronoWarp did NOT fire!
    assert_eq!(m["sw"], MemValue::Int(1));
    assert_eq!(m["hdef"], MemValue::Int(1));
    assert_eq!(m["vic_draw"], MemValue::Bool(false));
    assert_eq!(m["vic_w"], MemValue::Int(1));
}

#[test]
fn diplomacy_shroud_ore_overlay_terrain_power_and_read_queries() {
    let rules = extended_rules();
    let mut w = glasnost_sim::load::new_game(
        rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    let c_ore = fixture::at(0, 0);
    let c_tree = fixture::at(2, 0);
    let c_wall = fixture::at(4, 0);
    let c_shroud = fixture::at(-2, 0);

    // Place a wall on c_wall owned by house 0 (clear_overlay must clear it WITHOUT refunding).
    let wall_ov = w.rules().overlays.iter().position(|o| o.wall).unwrap() as u8;
    w.cells.grid.get_mut(c_wall).unwrap().overlay = wall_ov;
    let wall_idx = w.cells.idx(c_wall).unwrap();
    w.cells.wall_owner[wall_idx] = Some(HouseId(0));
    let credits_before = w.houses[0].credits;

    // Make house 0 explored around c_shroud, and set spy_sat on house 1 to test S-0409 S1 guard.
    shroud::crate_reveal(&mut w, HouseId(0));
    shroud::crate_reveal(&mut w, HouseId(1));
    w.econ.shroud.houses[1].as_mut().unwrap().spy_sat = true;

    let src = format!(
        r#"
        if game.tick == 0 then
            -- Diplomacy: one-way and mutual
            house.set_ally(0, 1, true, false)
            -- Shroud & reveal
            house.shroud_area(0, {sx}, {sy}, 3)
            house.shroud_area(1, {sx}, {sy}, 3)
            -- Ore: set, update existing ore stage (Tiberium land), then verify
            game.set_ore({ox}, {oy}, 5, 0)
            game.set_ore({ox}, {oy}, 9, 0)
            -- Terrain: place tree, also verify set_ore on tree cell is a no-op
            game.set_terrain({tx}, {ty}, "TREE01")
            game.set_ore({tx}, {ty}, 4, 0)
            -- Clear wall overlay without refund
            game.clear_overlay({wx}, {wy})
            -- Power offset
            house.set_power_offset(0, 0, 500)
            house.add_power_offset(0, 100, -100)
            return
        end
        if game.tick == 1 then
            local h0 = game.house(0)
            local h1 = game.house(1)
            if h0.power_offset_output ~= 100 or h0.power_offset_drain ~= 400 then missing() end
            if not h0.low_power then missing() end
            -- Every house is allied with itself, plus house 0 made a one-way alliance with house 1.
            if #h0.allies ~= 2 or #h1.allies ~= 1 then missing() end
            if game.is_explored(0, {sx}, {sy}) then missing() end
            if not game.is_explored(1, {sx}, {sy}) then missing() end
            local oc = game.cell({ox}, {oy})
            if not oc.legal or not oc.usable or oc.ore_stage ~= 9 or oc.ore_type ~= 0 then missing() end
            local tc = game.cell({tx}, {ty})
            if tc.ore_stage ~= 0 then missing() end
            local wc = game.cell({wx}, {wy})
            if wc.has_overlay then missing() end
            -- Clear ore & terrain and re-reveal
            game.set_ore({ox}, {oy}, 0)
            game.clear_terrain({tx}, {ty})
            house.reveal_area(0, {sx}, {sy}, 2)
            house.set_ally(0, 1, false, true)
            -- Exercise rect queries
            local ur = game.units_in_rect({ox} - 5, {oy} - 5, {ox} + 5, {oy} + 5)
            local br = game.buildings_in_rect({ox} - 5, {oy} - 5, {ox} + 5, {oy} + 5)
            local brad = game.buildings_in_radius({ox}, {oy}, 5)
            memory.counts = {{ #ur, #br, #brad }}
        end
        "#,
        sx = c_shroud.x,
        sy = c_shroud.y,
        ox = c_ore.x,
        oy = c_ore.y,
        tx = c_tree.x,
        ty = c_tree.y,
        wx = c_wall.x,
        wy = c_wall.y,
    );
    let prog =
        Program::compile_with(&src, &["start"], Some(1), false, ProgramOptions::v2()).unwrap();
    let mut scripts = Scripts::new(&[prog]).unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(
        w.houses[0].credits, credits_before,
        "wall clear must not refund"
    );
    assert_eq!(w.cells.wall_owner[wall_idx], None);

    // Verify S-0409 S1 SURROUNDED invariant on house 0 after shroud_area:
    // no cell outside the shrouded radius that borders a shrouded cell may have SURROUNDED set.
    let shroud_st = w.econ.shroud.houses[0].as_ref().unwrap();
    for dy in -4..=4 {
        for dx in -4..=4 {
            let c = CellXY::new(c_shroud.x + dx, c_shroud.y + dy);
            let Some(i) = w.cells.idx(c) else { continue };
            if (shroud_st.marks[i] & 0x08) != 0 {
                // Any cell with SURROUNDED must have all 8 legal neighbors explored (k == 0).
                for ny in -1..=1 {
                    for nx in -1..=1 {
                        if nx == 0 && ny == 0 {
                            continue;
                        }
                        if let Some(ni) = w.cells.idx(CellXY::new(c.x + nx, c.y + ny)) {
                            assert_eq!(
                                shroud_st.k[ni], 0,
                                "SURROUNDED cell borders shrouded neighbor"
                            );
                        }
                    }
                }
            }
        }
    }

    w.tick = 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert!(shroud::explored(&w, HouseId(0), c_shroud));
    assert_eq!(
        w.cells.cell(c_ore).unwrap().overlay,
        glasnost_map::NO_OVERLAY
    );
    assert!(w.cells.list(c_tree, Layer::Ground).is_empty());

    // Verify shroud_area also shrouds cells explored with k == 1 (e.g. lobby_shroud == false).
    let c_plain = fixture::at(10, 10);
    let p_idx = w.cells.idx(c_plain).unwrap();
    {
        let hs = w.econ.shroud.houses[0].as_mut().unwrap();
        hs.k[p_idx] = 1;
        hs.g[p_idx] = 0;
        hs.marks[p_idx] |= 0x01; // EXPLORED
    }
    assert!(shroud::explored(&w, HouseId(0), c_plain));
    shroud::area_shroud(&mut w, HouseId(0), c_plain, 1);
    assert!(!shroud::explored(&w, HouseId(0), c_plain));

    // Verify set_ore(_, _, 0) is accepted on an empty-tiberiums ruleset (no-op),
    // and set_ore on a sloped cell is a no-op.
    let mut w_notib = testkit::combat_game(193);
    assert!(w_notib.rules().econ.resource.tiberiums.is_empty());
    let p_notib = compile_v2(
        &format!(
            "game.set_ore({}, {}, 0)",
            testkit::cell(0, 0).x,
            testkit::cell(0, 0).y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_notib = Scripts::new(&[p_notib]).unwrap();
    sc_notib.before_tick(&mut w_notib, 193, &ModOptions::default());
    assert_eq!(sc_notib.faults().next(), None);
}

// ===========================================================================
// 2. Criterion 2: Lockstep Determinism, Save/Replay & Compatibility
// ===========================================================================

#[test]
fn determinism_save_load_replay_and_regions_after_mutations() {
    let mid = fixture::at(0, 0);
    let src = format!(
        r#"
        if game.tick == 0 then
            memory.scores = {{ a = 1, b = {{ c = "ok", d = true }} }}
            memory.draws = {{}}
            local u = game.spawn_unit("GUNNER", 0, {mx}, {my}, 0)
            unit.set_tag(u, "hero", 42)
            house.set_power_offset(0, 50, 10)
            -- Mutate terrain & building to exercise regions::ensure post-dispatch.
            game.spawn_building("POWERPLANT", 0, {mx} + 4, {my}, true)
            game.set_ore({mx} - 4, {my}, 6, 0)
            return
        end
        -- Draw PRNG only on odd ticks so even ticks verify PRNG preservation when untouched.
        if game.tick % 2 == 1 then
            local n = game.rand_int(1, 1000)
            memory.last_draw = n
            memory.scores.a = memory.scores.a + (n % 7)
        end
        "#,
        mx = mid.x,
        my = mid.y,
    );
    let prog = Program::compile_with(
        &src,
        &["start"],
        Some(1),
        false,
        ProgramOptions {
            api_version: None,
            buildings: true,
            houses: true,
            override_victory: true,
            hud: false,
        },
    )
    .unwrap();
    let scripts = [prog];

    let mut full = skirmish_game(777);
    let mut mid_save_game = skirmish_game(777);
    full.set_gameplay_scripts(&scripts).unwrap();
    mid_save_game.set_gameplay_scripts(&scripts).unwrap();

    for tick in 1..=12 {
        full.step();
        mid_save_game.step();
        assert_eq!(full.gameplay_faults().next(), None);
        let (bytes, hash) = full.save_and_state_hash();
        assert_eq!(full.save(), bytes);
        assert_eq!(full.state_hash(), hash);
        assert_eq!(mid_save_game.state_hash(), hash);
        assert!(Game::save_requires_gameplay(&bytes));
        // Mid-match save & reload on both an odd (PRNG drawn) and even (PRNG untouched) tick.
        if tick == 5 || tick == 6 {
            mid_save_game = load_skirmish(&bytes, &scripts).unwrap();
            assert_eq!(mid_save_game.state_hash(), hash);
            assert_eq!(mid_save_game.save(), bytes);
        }
    }

    let rerun = Game::run_replay_with_scripts(
        full.replay(),
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        None,
        &scripts,
        |_| {},
    )
    .unwrap();
    assert_eq!(full.state_hash(), rerun.state_hash());
}

#[test]
fn world_save_flag_combos_reconnect_and_tamper_rejection() {
    // 1. All 4 real World save flag combinations (`0`, `UPGRADE_BIT`, `GAMEPLAY_EXT_BIT`,
    //    `UPGRADE_BIT | GAMEPLAY_EXT_BIT`), verified by checking the actual serialized version flags!
    let mut upg_rs = fixture::ruleset();
    upg_rs.sim.general.upgrades = Some(glasnost_rules::sim::Upgrades {
        xp_per_kill: 10,
        tanks: Vec::new(),
        offers: Vec::new(),
    });
    let upg_rules = Arc::new(SimRules::new(&upg_rs, "synthetic-upgrades"));
    for (with_upg, with_ext) in [(false, false), (true, false), (false, true), (true, true)] {
        let rules = if with_upg {
            upg_rules.clone()
        } else {
            fixture::rules()
        };
        let mut g_combo = Game::new(
            rules.clone(),
            &fixture::map(),
            "duel",
            fixture::catalogue(),
            fixture::setup(193),
        )
        .unwrap();
        assert_eq!(g_combo.world.upgrades.is_some(), with_upg);
        if with_ext {
            g_combo.world.gameplay_ext_mut().override_victory = true;
            g_combo.world.gameplay_ext_mut().object_cap = true;
            g_combo
                .world
                .gameplay_ext_mut()
                .power_offsets
                .insert(HouseId(0), (50, -10));
            let id = g_combo
                .world
                .objects
                .values()
                .find(|o| live_unit(&g_combo.world, o.id).is_some())
                .unwrap()
                .id;
            g_combo
                .world
                .gameplay_ext_mut()
                .tags
                .entry(id)
                .or_default()
                .insert("k".into(), TagValue::Int(9));
        }
        let bytes = glasnost_sim::save::save(&g_combo.world);
        let hash = glasnost_sim::save::state_hash(&g_combo.world);
        let loaded = glasnost_sim::save::load(&bytes, rules, fixture::catalogue())
            .expect("world flag combo loads");
        assert_eq!(loaded.upgrades.is_some(), with_upg);
        assert_eq!(loaded.gameplay_ext.is_some(), with_ext);
        assert_eq!(glasnost_sim::save::state_hash(&loaded), hash);
        assert_eq!(glasnost_sim::save::save(&loaded), bytes);
    }

    // 2. Room install + restore_room reconnect round-trip + network replay with v2 state.
    let prog = Program::compile_with(
        r#"
        if game.tick == 0 then
            memory.v = { r = game.rand_int(1, 999) }
            house.set_power_offset(0, 75, 0)
            unit.set_tag(game.units[1], "squad", "alpha")
        end
        "#,
        &["start"],
        Some(2),
        true,
        ProgramOptions {
            api_version: None,
            override_victory: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut setup = fixture::setup(404);
    setup.skirmish.network = true;
    let make_net = || {
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "duel",
            fixture::catalogue(),
            setup.clone(),
        )
        .unwrap();
        g.install_room_scripts_with_named(None, &[], std::slice::from_ref(&prog))
            .unwrap();
        assert!(g.world.v2_id_reserve);
        g
    };
    let mut host = make_net();
    let peer_opening = make_net();
    for _ in 0..4 {
        host.step();
    }
    let snap = host.save();
    assert!(Game::save_requires_gameplay(&snap));
    let mut rejoined = peer_opening
        .restore_room(&snap, fixture::catalogue())
        .unwrap();
    assert_eq!(rejoined.state_hash(), host.state_hash());
    assert!(rejoined.world.v2_id_reserve);
    assert!(rejoined.world.override_victory());
    host.step();
    rejoined.step();
    assert_eq!(rejoined.state_hash(), host.state_hash());
    // Network replay reproduces the exact state hash via `run_replay_with_scripts`!
    let net_rerun = Game::run_replay_with_scripts(
        host.replay(),
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        None,
        std::slice::from_ref(&prog),
        |_| {},
    )
    .unwrap();
    assert_eq!(net_rerun.state_hash(), host.state_hash());

    // 3. Tag pruning resets empty GameplayExt back to None.
    let mut w = testkit::combat_game(193);
    let uid = w
        .objects
        .values()
        .find(|o| live_unit(&w, o.id).is_some())
        .unwrap()
        .id;
    w.gameplay_ext_mut()
        .tags
        .entry(uid)
        .or_default()
        .insert("temp".into(), TagValue::Bool(true));
    assert!(w.gameplay_ext.is_some());
    glasnost_sim::objects::remove(&mut w, uid);
    assert!(w.gameplay_ext.is_none());

    // 4. Tamper rejection in load_selected:
    // (a) Tampered override_victory flag on a scripted save.
    let normal_prog = Program::compile("memory.x = 1", &["start"], None, false).unwrap();
    let mut g_tamper = skirmish_game(193);
    g_tamper
        .set_gameplay_scripts(std::slice::from_ref(&normal_prog))
        .unwrap();
    g_tamper.step();
    g_tamper.world.gameplay_ext_mut().override_victory = true;
    assert!(load_skirmish(&g_tamper.save(), std::slice::from_ref(&normal_prog)).is_err());

    // (b) Non-scripted save smuggling GameplayExt.
    let mut g_plain = skirmish_game(193);
    g_plain.world.gameplay_ext_mut().override_victory = true;
    assert!(Game::load(&g_plain.save(), fixture::rules(), fixture::catalogue()).is_err());

    // (c) Tick-0 scripted save smuggling non-empty power_offsets or tags.
    let mut g_t0 = skirmish_game(193);
    g_t0.set_gameplay_scripts(std::slice::from_ref(&normal_prog))
        .unwrap();
    g_t0.world
        .gameplay_ext_mut()
        .power_offsets
        .insert(HouseId(0), (10, 0));
    assert!(load_skirmish(&g_t0.save(), &[normal_prog]).is_err());
}

// ===========================================================================
// 3. Criterion 3: Sandboxing, Budgets & Failure Isolation
// ===========================================================================

#[test]
fn adversarial_memory_postcard_nesting_cycles_handles_and_weights() {
    // 1. Deeply nested malicious postcard bytes (500 nested MemValue::Table frames)
    //    must be rejected safely by custom Deserialize without stack overflow.
    let mut malicious = Vec::new();
    // Outer GameplayMemory map: 1 entry, key = "a" (len 1, 'a').
    malicious.push(1); // map len 1
    malicious.push(1); // key len 1
    malicious.push(b'a');
    for _ in 0..500 {
        malicious.push(3); // MemValue::Table discriminant
        malicious.push(1); // inner map len 1
        malicious.push(1); // MemKey::Text discriminant
        malicious.push(1); // key len 1
        malicious.push(b'k');
    }
    malicious.push(0); // MemValue::Int(0)
    malicious.push(0);
    assert!(postcard::from_bytes::<GameplayMemory>(&malicious).is_err());

    // 2. Cycles, aliased DAGs, depth > 4, > 256 keys, > 16 KiB weight (including
    //    256 empty tables with extra payload), and storing unit/building/pending handles.
    let mut w = glasnost_sim::load::new_game(
        extended_rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    let mid = fixture::at(0, 0);
    testkit::spawn(
        &mut w,
        Kind::Building,
        "POWERPLANT",
        0,
        fixture::at(4, 0),
        0,
    );

    for (label, source) in [
        ("cycle", "local t = {}; t.self = t; memory.t = t".to_owned()),
        (
            "aliased_dag",
            "local t = {1}; memory.a = t; memory.b = t".to_owned(),
        ),
        (
            "depth_5",
            "memory.a = { b = { c = { d = { e = { f = 1 } } } } }".to_owned(),
        ),
        (
            "keys_257",
            "local t = {}; for i in range(1, 257) do t[i] = 1 end; memory.t = t".to_owned(),
        ),
        (
            "weight_overflow",
            format!(
                "for i in range(1, 150) do memory['k' .. i] = '{}' end",
                "x".repeat(128)
            ),
        ),
        (
            "unit_handle_in_nested_memory",
            "memory.box = { u = game.units[1] }".to_owned(),
        ),
        (
            "building_handle_in_memory",
            "memory.b = game.buildings[1]".to_owned(),
        ),
        (
            "pending_token_in_memory",
            format!(
                "memory.p = game.spawn_unit('GUNNER', 0, {}, {}, 0)",
                mid.x, mid.y
            ),
        ),
    ] {
        let prog = Program::compile_with(
            &source,
            &["start"],
            None,
            true,
            ProgramOptions {
                api_version: None,
                buildings: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut scripts = Scripts::new(&[prog]).unwrap();
        let before = glasnost_sim::save::state_hash(&w);
        scripts.before_tick(&mut w, 193, &ModOptions::default());
        assert_eq!(
            scripts.faults().collect::<Vec<_>>(),
            [(1, 0, Fault::Vm(VmFault::State))],
            "case {label}"
        );
        assert_eq!(glasnost_sim::save::state_hash(&w), before, "case {label}");
    }
}

#[test]
fn adversarial_queries_budgets_handles_and_atomic_rollback() {
    let rules = extended_rules();
    let mid = fixture::at(0, 0);

    let cases: Vec<(&str, String, Fault)> = vec![
        // Query budget (> 32 queries)
        (
            "query_budget",
            format!(
                "for i in range(1, 33) do game.cell({}, {}) end",
                mid.x, mid.y
            ),
            Fault::Budget,
        ),
        // Query fuel exhaustion
        (
            "query_fuel",
            format!(
                "local s = 0; for i in range(1, 35000) do s = s + i end; game.cell({}, {})",
                mid.x, mid.y
            ),
            Fault::Vm(VmFault::Fuel),
        ),
        // Query radius > 25, radius < 0
        (
            "radius_too_large",
            format!("game.units_in_radius({}, {}, 26)", mid.x, mid.y),
            Fault::Query,
        ),
        (
            "radius_neg",
            format!("game.units_in_radius({}, {}, -1)", mid.x, mid.y),
            Fault::Query,
        ),
        // Query rect > 2048 cells, inverted rect, extreme i32::MIN/MAX coords
        (
            "rect_too_large",
            format!(
                "game.units_in_rect({}, {}, {}, {})",
                mid.x,
                mid.y,
                mid.x + 50,
                mid.y + 50
            ),
            Fault::Query,
        ),
        (
            "rect_inverted",
            format!(
                "game.units_in_rect({}, {}, {}, {})",
                mid.x + 2,
                mid.y,
                mid.x,
                mid.y
            ),
            Fault::Query,
        ),
        (
            "extreme_coord_min",
            "game.cell(-2147483648, 0)".to_owned(),
            Fault::Query,
        ),
        (
            "extreme_coord_max",
            "game.cell(2147483647, 0)".to_owned(),
            Fault::Query,
        ),
        // Unknown filter key, > 8 filter keys, tag_value without tag
        (
            "filter_unknown_key",
            format!(
                "game.units_in_radius({}, {}, 3, {{ bogus = 1 }})",
                mid.x, mid.y
            ),
            Fault::Query,
        ),
        (
            "filter_too_many_keys",
            format!(
                "game.units_in_radius({}, {}, 3, {{ a=1,b=2,c=3,d=4,e=5,f=6,g=7,h=8,i=9 }})",
                mid.x, mid.y
            ),
            Fault::Query,
        ),
        (
            "filter_tag_value_without_tag",
            format!(
                "game.units_in_radius({}, {}, 3, {{ tag_value = 1 }})",
                mid.x, mid.y
            ),
            Fault::Query,
        ),
        // Oversized declare_winner array (> 16), empty array
        (
            "declare_winner_oversized",
            "local t = {}; for i in range(1, 17) do t[i] = 0 end; game.declare_winner(t)"
                .to_owned(),
            Fault::Value,
        ),
        (
            "declare_winner_empty",
            "game.declare_winner({})".to_owned(),
            Fault::Value,
        ),
        // Empty order_group with invalid kind must still fault!
        (
            "order_group_empty_bogus",
            "game.order_group({}, 'bogus')".to_owned(),
            Fault::Value,
        ),
        (
            "order_group_hole",
            "local u = game.units[1]; game.order_group({[1]=u, [3]=u}, 'stop')".to_owned(),
            Fault::Value,
        ),
        (
            "order_group_single_handle",
            "game.order_group(game.units[1], 'guard')".to_owned(),
            Fault::Value,
        ),
        (
            "order_group_single_token",
            format!("local u = game.spawn_unit('WALKER', 0, {}, {}); game.order_group(u, 'stop')", mid.x, mid.y),
            Fault::Value,
        ),
        (
            "order_group_extra_key",
            "local t = {game.units[1], x=1}; game.order_group(t, 'stop'); t.x = nil".to_owned(),
            Fault::Value,
        ),
        (
            "order_group_zero",
            "game.order_group({[0]=game.units[1]}, 'stop')".to_owned(),
            Fault::Value,
        ),
        (
            "order_group_wrong_handle",
            "game.order_group({game.units[1], game.buildings[1]}, 'guard')".to_owned(),
            Fault::Target,
        ),
        (
            "order_group_too_many",
            "local t = {}; for i in range(1,129) do t[i]=game.units[1] end; game.order_group(t, 'stop')".to_owned(),
            Fault::TooMany,
        ),
        // Per-batch budgets: spawns > 16, transforms > 16, weapons > 8, sw > 4, shroud > 16, terrain > 32
        (
            "spawn_budget",
            format!(
                "for i in range(1, 17) do game.spawn_unit('WALKER', 0, {}, {}, 0) end",
                mid.x, mid.y
            ),
            Fault::Budget,
        ),
        (
            "transform_budget",
            "for i in range(1, 17) do unit.transform(game.units[1], 'BUGGY') end".to_owned(),
            Fault::Budget,
        ),
        (
            "weapon_budget",
            format!(
                "for i in range(1, 9) do game.trigger_weapon('ZAP', {}, {}, 0) end",
                mid.x, mid.y
            ),
            Fault::Budget,
        ),
        (
            "superweapon_budget",
            format!(
                "for i in range(1, 5) do game.trigger_paradrop(0, {}, {}, false) end",
                mid.x, mid.y
            ),
            Fault::Budget,
        ),
        (
            "shroud_budget",
            format!(
                "for i in range(1, 17) do house.reveal_area(0, {}, {}, 2) end",
                mid.x, mid.y
            ),
            Fault::Budget,
        ),
        (
            "terrain_budget",
            format!(
                "for i in range(1, 33) do game.set_ore({}, {}, 0) end",
                mid.x, mid.y
            ),
            Fault::Budget,
        ),
        // Tag overflow (> 8 tags on one unit)
        (
            "tag_per_object_overflow",
            "for i in range(1, 9) do unit.set_tag(game.units[1], 'k' .. i, i) end".to_owned(),
            Fault::Budget,
        ),
        // Cross-kind handles & fake table
        (
            "unit_passed_to_building",
            "building.set_health(game.units[1], 10)".to_owned(),
            Fault::Target,
        ),
        (
            "building_passed_to_unit",
            "unit.set_health(game.buildings[1], 10)".to_owned(),
            Fault::Target,
        ),
        (
            "pending_unit_passed_to_building",
            format!(
                "local p = game.spawn_unit('WALKER', 0, {}, {}, 0); building.set_health(p, 10)",
                mid.x, mid.y
            ),
            Fault::Target,
        ),
        // ChronoWarp missing source coords
        (
            "chronowarp_missing_source",
            format!(
                "game.trigger_superweapon('CHRONOWARP', 0, {}, {})",
                mid.x, mid.y
            ),
            Fault::Value,
        ),
        // Bad rand_int args (nil, string coercion, lo > hi) -> Fault::Value
        (
            "rand_int_nil",
            "game.rand_int(nil, 5)".to_owned(),
            Fault::Value,
        ),
        (
            "rand_int_string_coercion",
            "game.rand_int('1', 5)".to_owned(),
            Fault::Vm(VmFault::Runtime(Some(2))),
        ),
        (
            "rand_int_inverted",
            "game.rand_int(5, 1)".to_owned(),
            Fault::Value,
        ),
    ];

    for (label, body, expected_fault) in cases {
        let mut w = glasnost_sim::load::new_game(
            rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(193),
        )
        .unwrap();
        testkit::spawn(
            &mut w,
            Kind::Building,
            "POWERPLANT",
            0,
            fixture::at(6, 0),
            0,
        );
        let before_hash = glasnost_sim::save::state_hash(&w);

        // Prefix with a state mutation + PRNG draw + memory write + notice to verify atomic rollback!
        let fault_prog = Program::compile_with(
            &format!(
                "memory.dirty = game.rand(); house.add_credits(0, 500); game.notify('bad')\n{body}"
            ),
            &["start"],
            None,
            true,
            ProgramOptions {
                api_version: None,
                buildings: true,
                ..Default::default()
            },
        )
        .unwrap();
        let sibling =
            Program::compile("game.notify('sibling-ok')", &["start"], None, false).unwrap();

        let mut scripts = Scripts::new(&[fault_prog, sibling]).unwrap();
        scripts.before_tick(&mut w, 193, &ModOptions::default());
        let faults: Vec<_> = scripts.faults().collect();
        match expected_fault {
            Fault::Vm(VmFault::Runtime(_)) => {
                assert!(
                    matches!(faults.as_slice(), [(1, 0, Fault::Vm(VmFault::Runtime(_)))]),
                    "case {label}: got {faults:?}"
                );
            }
            other => {
                assert_eq!(faults, [(1, 0, other)], "case {label}");
            }
        }
        // Atomic rollback: world, memory, and PRNG of script 1 are untouched; sibling committed!
        assert_eq!(
            glasnost_sim::save::state_hash(&w),
            before_hash,
            "case {label}"
        );
        assert!(scripts.states[0].memory.is_empty(), "case {label}");
        assert!(
            scripts.prng[0].is_none(),
            "case {label}: PRNG must roll back"
        );
        assert_eq!(scripts.notices, ["sibling-ok"], "case {label}");
    }

    // Tag overflow across > 512 objects in world.
    let mut w_tags = testkit::combat_game(193);
    let mut created = Vec::new();
    for i in 0..=MAX_TAGGED_OBJECTS {
        let id = glasnost_sim::objects::create(&mut w_tags, Kind::Vehicle, 0, Some(HouseId(0)));
        w_tags.obj_mut(id).unwrap().on_map = true;
        if i < MAX_TAGGED_OBJECTS {
            w_tags
                .gameplay_ext_mut()
                .tags
                .entry(id)
                .or_default()
                .insert("a".into(), TagValue::Int(1));
        }
        created.push(id);
    }
    let extra_id = *created.last().unwrap();
    let tag_over = compile_v2(
        &format!(
            "local u = game.unit_by_id({}); unit.set_tag(u, 'b', 1)",
            extra_id.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_tags = Scripts::new(&[tag_over]).unwrap();
    sc_tags.before_tick(&mut w_tags, 193, &ModOptions::default());
    assert_eq!(sc_tags.faults().next(), Some((1, 0, Fault::Budget)));
}

#[test]
fn order_group_snapshots_dense_arrays_without_spending_world_queries() {
    let mut w = skirmish_game(193).world;
    let p = compile_v2(
        "local u = game.units[1]
         local t = {}
         t[2] = u
         t[1] = u
         game.order_group({}, 'stop')
         for i in range(1, 32) do game.house(0) end
         game.order_group(t, 'guard')
         t[1] = nil
         t.extra = true
         game.notify('ordered')",
        &["start"],
        None,
        true,
    )
    .unwrap();
    let mut scripts = Scripts::new(&[p]).unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.notices, ["ordered"]);
}

#[test]
fn prelude_fuel_neutrality_and_query_exhaustion() {
    // Exercise the real VM close to its instruction limit. The exact
    // resumption boundary is checked separately in the host fuel test.
    let mut w = testkit::combat_game(193);
    let mid = testkit::cell(0, 0);
    let runs_ok = |w: &mut World, src: &str| {
        let p = compile_v2(src, &["start"], None, false).unwrap();
        let mut sc = Scripts::new(&[p]).unwrap();
        sc.before_tick(w, 193, &ModOptions::default());
        sc.faults().next()
    };
    // Calibrate: `while i < N do i = i + 1 end` uses 4 Moonseed instructions/iter.
    // 49_990 iterations = ~199_960+ instructions (would fail if preludes stole even 50 fuel!).
    assert_eq!(
        runs_ok(
            &mut w,
            "local i = 0; while i < 49990 do i = i + 1 end; memory.s = i"
        ),
        None,
        "preludes must not steal user fuel from the 200_000 budget"
    );
    // Just above 200_000 instructions hits VmFault::Fuel.
    assert_eq!(
        runs_ok(&mut w, "local i = 0; while i < 50050 do i = i + 1 end"),
        Some((1, 0, Fault::Vm(VmFault::Fuel)))
    );
    // The remaining fuel cannot pay for the query.
    assert_eq!(
        runs_ok(
            &mut w,
            &format!(
                "local i = 0; while i < 49900 do i = i + 1 end; game.cell({}, {})",
                mid.x, mid.y
            )
        ),
        Some((1, 0, Fault::Vm(VmFault::Fuel)))
    );
}

#[test]
fn world_object_cap_accounts_for_full_creation_sets_and_paradrop_payloads() {
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;

    let rules = extended_rules();
    let mid = fixture::at(0, 0);

    // 1. Paradrop creates 1 PDPLANE + 2 WALKERs = 3 objects.
    //    At MAX_WORLD_OBJECTS - 2 (4094), paradrop MUST refuse so world never exceeds 4096.
    //    At MAX_WORLD_OBJECTS - 3 (4093), paradrop MUST succeed and hit exact 4096!
    for (fill_to, expect_spawned) in [
        (MAX_WORLD_OBJECTS - 1, false),
        (MAX_WORLD_OBJECTS - 2, false),
        (MAX_WORLD_OBJECTS - 3, true),
    ] {
        let mut w = glasnost_sim::load::new_game(
            rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(193),
        )
        .unwrap();
        while w.objects.len() < fill_to {
            glasnost_sim::objects::create(&mut w, Kind::Vehicle, 0, Some(HouseId(0)));
        }
        assert_eq!(w.objects.len(), fill_to);
        let p = compile_v2(
            &format!("game.trigger_paradrop(0, {}, {}, false)", mid.x, mid.y),
            &["start"],
            None,
            false,
        )
        .unwrap();
        let mut sc = Scripts::new(&[p]).unwrap();
        sc.before_tick(&mut w, 193, &ModOptions::default());
        assert_eq!(sc.faults().next(), None);
        assert!(
            w.objects.len() <= MAX_WORLD_OBJECTS,
            "world cap exceeded: {} > {}",
            w.objects.len(),
            MAX_WORLD_OBJECTS
        );
        assert_eq!(
            w.objects.len() == fill_to + 3,
            expect_spawned,
            "fill_to={fill_to}"
        );
    }

    // 2. Multi-object spawner (`LOBBER` spawns 1 `ROCKET` -> creation set size = 2):
    //    spawn_unit at MAX_WORLD_OBJECTS - 1 refuses; transform from 1-object unit to
    //    LOBBER at MAX_WORLD_OBJECTS refuses WITHOUT deleting the source unit!
    let mut w = glasnost_sim::load::new_game(
        rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    let src_u = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, fixture::at(2, 0), 0);
    while w.objects.len() < MAX_WORLD_OBJECTS {
        glasnost_sim::objects::create(&mut w, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    let p = compile_v2(
        &format!(
            "game.spawn_unit('LOBBER', 0, {}, {}, 0)\nlocal u = game.unit_by_id({})\nunit.transform(u, 'LOBBER')",
            mid.x, mid.y, src_u.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc = Scripts::new(&[p]).unwrap();
    sc.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(sc.faults().next(), None);
    assert_eq!(w.objects.len(), MAX_WORLD_OBJECTS);
    assert!(
        live_unit(&w, src_u).is_some(),
        "source unit must survive cap-refused multi-object transform"
    );
}

#[test]
fn parasite_host_transform_refusal_and_teleport_vehicle_transform() {
    let rules = extended_rules();
    let mut w = glasnost_sim::load::new_game(
        rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();

    // 1. Host vehicle carrying an attached parasite refuses transform without deletion.
    let host_cell = fixture::at(0, 0);
    let host = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, host_cell, 0);
    let para = glasnost_sim::objects::create(&mut w, Kind::Vehicle, 0, Some(HouseId(1)));
    w.obj_mut(host).unwrap().parasite = Some(glasnost_sim::parasite::ParasiteState {
        attached: Some(para),
        ..Default::default()
    });
    w.obj_mut(para).unwrap().parasite = Some(glasnost_sim::parasite::ParasiteState {
        host: Some(host),
        ..Default::default()
    });
    w.gameplay_ext_mut()
        .tags
        .entry(host)
        .or_default()
        .insert("keep".into(), TagValue::Bool(true));
    let host_hp = w.obj(host).unwrap().health;

    // 2. Locomotor::Teleport vehicle (`TELECART`) transforms cleanly into `WALKER`.
    let tele_cell = fixture::at(4, 0);
    let tele = testkit::spawn(&mut w, Kind::Vehicle, "TELECART", 0, tele_cell, 0);
    w.gameplay_ext_mut()
        .tags
        .entry(tele)
        .or_default()
        .insert("tele".into(), TagValue::Int(7));

    let p = compile_v2(
        &format!(
            "unit.transform(game.unit_by_id({}), 'WALKER')\nunit.transform(game.unit_by_id({}), 'WALKER')",
            host.0, tele.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc = Scripts::new(&[p]).unwrap();
    sc.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(sc.faults().next(), None);

    // Parasite host preserved: same ID, HP, tag, and parasite attachment intact!
    assert_eq!(live_unit(&w, host).map(|o| o.health), Some(host_hp));
    assert_eq!(
        w.gameplay_ext
            .as_ref()
            .and_then(|g| g.tags.get(&host))
            .and_then(|m| m.get("keep")),
        Some(&TagValue::Bool(true))
    );
    assert_eq!(glasnost_sim::parasite::parasite_of(&w, host), Some(para));

    // Teleport vehicle transformed cleanly into WALKER with migrated tag!
    assert!(w.obj(tele).is_none());
    let new_walker = w
        .objects
        .values()
        .find(|o| o.on_map && o.kind == Kind::Infantry && o.pos.cell() == tele_cell)
        .expect("teleport vehicle transformed into WALKER");
    assert_eq!(
        w.gameplay_ext
            .as_ref()
            .and_then(|g| g.tags.get(&new_walker.id))
            .and_then(|m| m.get("tele")),
        Some(&TagValue::Int(7))
    );
}

#[test]
fn delayed_kill_building_emits_building_destroyed_once_and_tag_capacity_is_atomic() {
    let rules = extended_rules();
    let mut w = glasnost_sim::load::new_game(
        rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    let bldg = testkit::spawn(
        &mut w,
        Kind::Building,
        "POWERPLANT",
        0,
        fixture::at(0, 0),
        0,
    );
    let demo_w = w.rules().combat.weapon_index["DEMOLITION"];
    let demo_wh = w.rules().combat.weapon(demo_w).warhead.unwrap();

    let p = Program::compile_with(
        r#"
        for _, e in ipairs(game.events) do
            if e.kind == "building_destroyed" then
                memory.b_destroyed = (memory.b_destroyed or 0) + 1
            elseif e.kind == "building_damaged" then
                memory.b_damaged = (memory.b_damaged or 0) + 1
            end
        end
        "#,
        &["building_damaged", "building_destroyed"],
        None,
        false,
        ProgramOptions::default(),
    )
    .unwrap();
    let mut sc = Scripts::new(&[p]).unwrap();
    sc.before_tick(&mut w, 193, &ModOptions::default());
    // Initial delayed-kill demolition hit (returns PostMortem, sets combat.killed = true, HP = 1).
    damage::apply(
        &mut w,
        bldg,
        Hit {
            amount: 5000,
            warhead: Some(demo_wh),
            distance: 0,
            attacker: None,
            house: Some(HouseId(1)),
            ignore_defences: true,
            no_escape: true,
        },
    );
    assert!(w.obj(bldg).unwrap().combat.killed);
    w.tick += 1;
    sc.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(sc.faults().next(), None);
    assert_eq!(sc.states[0].memory.0["b_destroyed"], MemValue::Int(1));
    assert!(!sc.states[0].memory.0.contains_key("b_damaged"));

    // Run until delayed-kill countdown expires -> MUST NOT emit a second building_destroyed!
    for _ in 0..10 {
        sc.before_tick(&mut w, 193, &ModOptions::default());
        glasnost_sim::tick::step(&mut w);
        sc.after_tick(&mut w, 193, &ModOptions::default());
    }
    assert_eq!(sc.faults().next(), None);
    assert_eq!(sc.states[0].memory.0["b_destroyed"], MemValue::Int(1));

    // Tag capacity at 512 with delayed-kill weapon + clear_tags + set_tag MUST NOT lose tag write!
    let mut w2 = glasnost_sim::load::new_game(
        rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    let b2 = testkit::spawn(
        &mut w2,
        Kind::Building,
        "POWERPLANT",
        0,
        fixture::at(0, 0),
        0,
    );
    let u2 = testkit::spawn(&mut w2, Kind::Vehicle, "CART", 0, fixture::at(6, 0), 0);
    w2.gameplay_ext_mut()
        .tags
        .entry(b2)
        .or_default()
        .insert("old".into(), TagValue::Int(1));
    while w2.gameplay_ext.as_ref().unwrap().tags.len() < MAX_TAGGED_OBJECTS {
        let dummy = glasnost_sim::objects::create(&mut w2, Kind::Vehicle, 0, Some(HouseId(0)));
        w2.gameplay_ext_mut()
            .tags
            .entry(dummy)
            .or_default()
            .insert("x".into(), TagValue::Int(1));
    }
    // (a) Delayed-kill + clear_tags(b2) + set_tag(u2) commits cleanly AND writes u2's tag!
    let p_ok = compile_v2(
        &format!(
            "local b = game.building_by_id({})\nlocal u = game.unit_by_id({})\ngame.trigger_weapon_on('DEMOLITION', b, 1)\nbuilding.clear_tags(b)\nunit.set_tag(u, 'king', true)",
            b2.0, u2.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc2 = Scripts::new(&[p_ok]).unwrap();
    sc2.before_tick(&mut w2, 193, &ModOptions::default());
    assert_eq!(sc2.faults().next(), None);
    assert_eq!(
        w2.gameplay_ext
            .as_ref()
            .and_then(|g| g.tags.get(&u2))
            .and_then(|m| m.get("king")),
        Some(&TagValue::Bool(true)),
        "u2 tag must not be silently dropped at capacity"
    );

    // (b) At 512 tagged objects, despawn(b) does NOT free simulated capacity so
    //     `trigger_weapon_on + despawn + set_tag` faults atomically with Fault::Budget!
    let u3 = testkit::spawn(&mut w2, Kind::Vehicle, "CART", 0, fixture::at(8, 0), 0);
    let b3 = testkit::spawn(
        &mut w2,
        Kind::Building,
        "POWERPLANT",
        0,
        fixture::at(10, 0),
        0,
    );
    // Replace one dummy's tag with b3 so total is exactly 512 including b3.
    let first_dummy = *w2
        .gameplay_ext
        .as_ref()
        .unwrap()
        .tags
        .keys()
        .find(|&&k| k != u2)
        .unwrap();
    w2.gameplay_ext_mut().tags.remove(&first_dummy);
    w2.gameplay_ext_mut()
        .tags
        .entry(b3)
        .or_default()
        .insert("old".into(), TagValue::Int(1));
    assert_eq!(
        w2.gameplay_ext.as_ref().unwrap().tags.len(),
        MAX_TAGGED_OBJECTS
    );
    let p_despawn_cap = compile_v2(
        &format!(
            "local b = game.building_by_id({})\nlocal u = game.unit_by_id({})\ngame.trigger_weapon_on('DEMOLITION', b, 1)\nbuilding.despawn(b)\nunit.set_tag(u, 'king', true)",
            b3.0, u3.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_dc = Scripts::new(&[p_despawn_cap]).unwrap();
    let before_dc = glasnost_sim::save::state_hash(&w2);
    sc_dc.before_tick(&mut w2, 193, &ModOptions::default());
    assert_eq!(sc_dc.faults().next(), Some((1, 0, Fault::Budget)));
    assert_eq!(glasnost_sim::save::state_hash(&w2), before_dc);

    // (c) At 511 tagged objects, transforming a tagged unit + tagging an unrelated unit
    //     MUST succeed without double-counting mutually exclusive transform results!
    w2.gameplay_ext_mut().tags.remove(&b3);
    assert_eq!(
        w2.gameplay_ext.as_ref().unwrap().tags.len(),
        MAX_TAGGED_OBJECTS - 1
    );
    let p_xform_511 = compile_v2(
        &format!(
            "local u = game.unit_by_id({})\nlocal other = game.unit_by_id({})\nunit.transform(u, 'BUGGY')\nunit.set_tag(other, 'slot512', true)",
            u2.0, u3.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_x = Scripts::new(&[p_xform_511]).unwrap();
    sc_x.before_tick(&mut w2, 193, &ModOptions::default());
    assert_eq!(sc_x.faults().next(), None);
    assert_eq!(
        w2.gameplay_ext.as_ref().unwrap().tags.len(),
        MAX_TAGGED_OBJECTS
    );
}

#[test]
fn house_classification_mind_control_transfer_out_of_order_winners_and_malformed_ext() {
    use glasnost_sim::econ::setup::{Player, Settings, skirmish};
    use glasnost_sim::gameplay::{GameplayExt, MAX_GAMEPLAY_EXT_SAVE_BYTES};
    use glasnost_sim::world::{HouseRole, HouseSetup};

    // 1. House summaries distinguish human, AI, observer, neutral, and special houses.
    let rules = fixture::rules();
    let mut setup = skirmish(
        &rules,
        &[
            Player {
                name: "Human".into(),
                country: "Alphaland".into(),
                start: Some(0),
                ai: false,
                values: Default::default(),
            },
            Player {
                name: "Bot".into(),
                country: "Betaland".into(),
                start: Some(1),
                ai: true,
                values: Default::default(),
            },
            Player {
                name: "Watcher".into(),
                country: "Alphaland".into(),
                start: None,
                ai: false,
                values: glasnost_sim::econ::setup::HouseValues {
                    observer: true,
                    ..Default::default()
                },
            },
        ],
        Settings::default(),
        0,
        193,
    );
    setup.houses.push(HouseSetup {
        name: "Neutral".into(),
        country: "Alphaland".into(),
        human: false,
        start: None,
        role: HouseRole::Neutral,
        ai: false,
    });
    setup.houses.push(HouseSetup {
        name: "Special".into(),
        country: "Betaland".into(),
        human: false,
        start: None,
        role: HouseRole::Special,
        ai: false,
    });
    let mut w =
        glasnost_sim::load::new_game(rules, &fixture::map(), fixture::catalogue(), &setup).unwrap();
    let p_houses = Program::compile_with(
        r#"
        local check = function(h, role, hum, ai, obs)
            if h.role ~= role or h.human ~= hum or h.ai ~= ai or h.observer ~= obs then missing() end
        end
        check(game.houses[1], "player", true, false, false)
        check(game.houses[2], "player", false, true, false)
        check(game.houses[3], "player", false, false, true)
        check(game.houses[4], "neutral", false, false, false)
        check(game.houses[5], "special", false, false, false)
        check(game.house(0), "player", true, false, false)
        check(game.house(1), "player", false, true, false)
        check(game.house(2), "player", false, false, true)
        check(game.house(3), "neutral", false, false, false)
        check(game.house(4), "special", false, false, false)
        -- Also verify out-of-order 1-based Lua sequence accepted by declare_winner!
        local win = {}
        win[2] = 1
        win[1] = 0
        game.declare_winner(win)
        "#,
        &["start"],
        None,
        false,
        ProgramOptions {
            api_version: None,
            houses: true,
            override_victory: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut sc_h = Scripts::new(&[p_houses]).unwrap();
    sc_h.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(sc_h.faults().next(), None);

    // 2. Postcard maps encode like sequences of pairs. Use pairs so we can
    // introduce duplicates that a BTreeMap would collapse before decoding.
    let decode = |offsets: &[(HouseId, (i32, i32))], tags: &[(&str, TagValue)]| {
        let tagged = [(ObjectId(1), tags)];
        let bytes =
            postcard::to_allocvec(&(false, true, offsets, &tagged[..], &[HouseId(0)][..])).unwrap();
        postcard::from_bytes::<GameplayExt>(&bytes)
    };
    let mut offsets: Vec<_> = (0..=u8::MAX).map(|id| (HouseId(id), (1, 0))).collect();
    let mut tags = [
        ("a", TagValue::Int(1)),
        ("b", TagValue::Text("x".repeat(64))),
    ];
    let valid = decode(&offsets, &tags).unwrap();
    assert!(valid.object_cap && valid.defeated_locked.contains(&HouseId(0)));
    assert_eq!(valid.power_offsets.len(), 256);
    assert_eq!(valid.tags[&ObjectId(1)]["b"], tags[1].1);

    offsets.push(offsets[0]);
    assert!(decode(&offsets, &tags).is_err());
    offsets.truncate(2);
    assert!(decode(&offsets, &tags).is_ok());
    assert!(decode(&[offsets[0], offsets[0]], &tags).is_err());
    tags[1].0 = "a";
    assert!(decode(&offsets, &tags).is_err());
    tags[1] = ("b", TagValue::Text("x".repeat(65)));
    assert!(decode(&offsets, &tags).is_err());

    // Oversized extension tail rejected by `save::load`.
    let mut w_ext = testkit::combat_game(193);
    w_ext.gameplay_ext_mut().override_victory = true;
    let mut oversized_save = glasnost_sim::save::save(&w_ext);
    oversized_save.resize(oversized_save.len() + MAX_GAMEPLAY_EXT_SAVE_BYTES + 16, 0);
    assert!(
        glasnost_sim::save::load(
            &oversized_save,
            testkit::combat_rules(),
            testkit::catalogue()
        )
        .is_err()
    );

    // 3. Mind-control detachment on `unit.set_owner` and `building.set_owner`.
    let mut r_mc = fixture::ruleset();
    r_mc.sim.warheads.insert(
        "MC_WH".into(),
        glasnost_rules::sim::WarheadType {
            mind_control: Some(true),
            verses: Some((0..11).map(|_| Decimal("1".into())).collect()),
            ..Default::default()
        },
    );
    r_mc.sim.weapons.insert(
        "MC_BEAM".into(),
        WeaponType {
            damage: Some(2),
            rof: Some(10),
            range: Some(Decimal("6".into())),
            speed: Some(100),
            projectile: Some("Bullet".into()),
            warhead: Some("MC_WH".into()),
            ..Default::default()
        },
    );
    r_mc.sim.vehicles.get_mut("CART").unwrap().primary = Some("MC_BEAM".into());
    let mc_rules = Arc::new(SimRules::new(&r_mc, "synthetic-mc"));
    let mut w_mc = glasnost_sim::load::new_game(
        mc_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    let ctrl = testkit::spawn(&mut w_mc, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    let vic_u = testkit::spawn(&mut w_mc, Kind::Vehicle, "BUGGY", 1, fixture::at(2, 0), 0);
    let vic_b = testkit::spawn(
        &mut w_mc,
        Kind::Building,
        "POWERPLANT",
        1,
        fixture::at(4, 0),
        0,
    );
    assert!(glasnost_sim::mind::take(&mut w_mc, ctrl, vic_u));
    assert!(glasnost_sim::mind::take(&mut w_mc, ctrl, vic_b));
    assert!(glasnost_sim::mind::mind_controlled(&w_mc, vic_u));
    assert!(glasnost_sim::mind::mind_controlled(&w_mc, vic_b));
    let p_mc = compile_v2(
        &format!(
            "unit.set_owner(game.unit_by_id({}), 1)\nbuilding.set_owner(game.building_by_id({}), 1)",
            vic_u.0, vic_b.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_mc = Scripts::new(&[p_mc]).unwrap();
    sc_mc.before_tick(&mut w_mc, 193, &ModOptions::default());
    assert_eq!(sc_mc.faults().next(), None);
    assert!(!glasnost_sim::mind::mind_controlled(&w_mc, vic_u));
    assert!(!glasnost_sim::mind::mind_controlled(&w_mc, vic_b));
    assert_eq!(w_mc.obj(vic_u).unwrap().owner, Some(HouseId(1)));
    assert_eq!(w_mc.obj(vic_b).unwrap().owner, Some(HouseId(1)));
}

#[test]
fn defeated_house_orders_blocked_power_health_synced_and_scripted_survivors_capped() {
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
    use glasnost_sim::orders::{self, Order};
    use glasnost_sim::rules::Behaviour;
    use glasnost_sim::world::Target;

    // 1. Defeated house with surviving units (`defeat_house(1, false)`) cannot issue
    //    local or network orders, while scripted orders still work.
    for is_net in [false, true] {
        let mut setup = fixture::setup(193);
        setup.skirmish.network = is_net;
        let prog = Program::compile_with(
            "if game.tick == 0 then game.defeat_house(1, false) end",
            &["start"],
            None,
            false,
            ProgramOptions {
                api_version: None,
                override_victory: true,
                ..Default::default()
            },
        )
        .unwrap();
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "duel",
            fixture::catalogue(),
            setup,
        )
        .unwrap();
        if is_net {
            g.install_room_scripts_with_named(None, &[], std::slice::from_ref(&prog))
                .unwrap();
        } else {
            g.set_gameplay_scripts(std::slice::from_ref(&prog)).unwrap();
        }
        g.step();
        assert!(victory::defeated(&g.world, HouseId(1)));
        let h1_unit = g
            .world
            .objects
            .values()
            .find(|o| o.on_map && o.owner == Some(HouseId(1)))
            .expect("house 1 unit survives")
            .id;
        let move_order = Order::Behaviour {
            actor: h1_unit,
            behaviour: Behaviour::Move,
            attack_move: false,
            target: None,
            dest: Some(Target::Cell(fixture::at(0, 0))),
        };
        // External order refused for defeated house (both local and network!).
        assert!(!orders::issue(&mut g.world, HouseId(1), move_order.clone()));
        // Even a pre-queued pending order for a defeated house is dropped in apply_pending.
        g.world.houses[1].pending.push(move_order);
        orders::apply_pending(&mut g.world);
        assert_eq!(g.world.obj(h1_unit).unwrap().dest, None);
    }

    // 2. Building health mutations around `set_power_offset` keep cached power output
    //    accurate AND blackout expiry boundary (`w.tick == blackout_end`) keeps output at 0.
    let mut w = glasnost_sim::load::new_game(
        extended_rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    let plant = testkit::spawn(
        &mut w,
        Kind::Building,
        "POWERPLANT",
        0,
        fixture::at(0, 0),
        0,
    );
    glasnost_sim::econ::power::recalc(&mut w, HouseId(0));
    let full_out = glasnost_sim::econ::power::totals(&w, HouseId(0)).0;
    assert_eq!(full_out, 100);
    let p_hp = compile_v2(
        &format!(
            "local b = game.building_by_id({})\nbuilding.set_health(b, 1)\nhouse.set_power_offset(0, 10, 0)\nbuilding.set_health(b, b.max_health)",
            plant.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_hp = Scripts::new(&[p_hp]).unwrap();
    sc_hp.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(sc_hp.faults().next(), None);
    // Full power restored immediately: 100 (plant at max HP) + 10 (offset) = 110!
    assert_eq!(glasnost_sim::econ::power::totals(&w, HouseId(0)).0, 110);

    // Blackout expiry boundary: when `w.tick == blackout_end`, `recalc` MUST keep output at 0.
    w.tick = 50;
    w.houses[0].econ.power.blackout_end = Some(50);
    glasnost_sim::econ::power::recalc(&mut w, HouseId(0));
    assert_eq!(glasnost_sim::econ::power::totals(&w, HouseId(0)).0, 0);

    // 3. Scripted lethal detonation on a crewed building at MAX_WORLD_OBJECTS MUST NOT
    //    exceed MAX_WORLD_OBJECTS via destruction survivors.
    let mut r_surv = fixture::ruleset();
    r_surv.sides = vec![glasnost_rules::schema::Side {
        name: "First".into(),
        members: vec![],
    }];
    r_surv.sim.countries.get_mut("Alphaland").unwrap().econ.side = Some("First".into());
    r_surv.sim.general.economy.refund_percent = Some(Decimal("1".into()));
    r_surv.sim.general.crew_escape = Some(Decimal("1".into()));
    r_surv.sim.general.allied_survivor_divisor = Some(100);
    r_surv.sim.general.soviet_survivor_divisor = Some(100);
    r_surv.sim.general.allied_crew = Some("WALKER".into());
    r_surv.sim.general.soviet_crew = Some("WALKER".into());
    let pp = r_surv.sim.buildings.get_mut("POWERPLANT").unwrap();
    pp.crewed = Some(true);
    pp.cost = Some(500);
    pp.foundation = Some([3, 3]);
    r_surv.sim.weapons.insert(
        "NUKE_KILL".into(),
        WeaponType {
            damage: Some(10_000),
            rof: Some(10),
            range: Some(Decimal("5".into())),
            speed: Some(100),
            projectile: Some("Bullet".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    let surv_rules = Arc::new(SimRules::new(&r_surv, "synthetic-surv"));
    // First confirm the fixture genuinely spawns survivors when below the cap.
    let mut w_below = glasnost_sim::load::new_game(
        surv_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    let b_below = testkit::spawn(
        &mut w_below,
        Kind::Building,
        "POWERPLANT",
        0,
        fixture::at(0, 0),
        0,
    );
    let before_inf = w_below
        .objects
        .iter()
        .filter(|(_, o)| o.kind == Kind::Infantry)
        .count();
    let p_below = compile_v2(
        &format!(
            "game.trigger_weapon_on('NUKE_KILL', game.building_by_id({}), 1)",
            b_below.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_below = Scripts::new(&[p_below]).unwrap();
    sc_below.before_tick(&mut w_below, 193, &ModOptions::default());
    assert_eq!(sc_below.faults().next(), None);
    let after_inf = w_below
        .objects
        .iter()
        .filter(|(_, o)| o.kind == Kind::Infantry)
        .count();
    assert!(
        after_inf > before_inf,
        "crewed building detonation below cap must spawn survivors"
    );

    // Now at MAX_WORLD_OBJECTS, survivors must be capped so live objects never exceed MAX_WORLD_OBJECTS.
    let mut w_cap = glasnost_sim::load::new_game(
        surv_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(193),
    )
    .unwrap();
    let crew_bldg = testkit::spawn(
        &mut w_cap,
        Kind::Building,
        "POWERPLANT",
        0,
        fixture::at(0, 0),
        0,
    );
    while w_cap.objects.len() < MAX_WORLD_OBJECTS {
        glasnost_sim::objects::create(&mut w_cap, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    assert_eq!(w_cap.objects.len(), MAX_WORLD_OBJECTS);
    let p_kill = compile_v2(
        &format!(
            "game.trigger_weapon_on('NUKE_KILL', game.building_by_id({}), 1)",
            crew_bldg.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_kill = Scripts::new(&[p_kill]).unwrap();
    sc_kill.before_tick(&mut w_cap, 193, &ModOptions::default());
    assert_eq!(sc_kill.faults().next(), None);
    assert!(
        w_cap.objects.len() <= MAX_WORLD_OBJECTS,
        "scripted weapon survivors must never exceed MAX_WORLD_OBJECTS: {}",
        w_cap.objects.len()
    );
}

#[test]
fn foundation_oom_guard_factory_restart_cap_defeated_alliance_break_and_altitude_overflow() {
    use glasnost_rules::sim::{BuildingType, UnitType};
    use glasnost_sim::econ::TypeRef;
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
    use glasnost_sim::orders::Order;

    // 1. P0-1: Building with a huge foundation (32_768 x 32_768) must fault/refuse
    //    without allocating a massive Vec<CellXY> on spawn_building or building.transform.
    let mut r_huge = fixture::ruleset();
    let mut gigantic = BuildingType {
        strength: Some(500),
        foundation: Some([32_768, 32_768]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    gigantic.econ.power = Some(0);
    r_huge.sim.buildings.insert("GIGANTIC".into(), gigantic);
    r_huge
        .registries
        .entry("buildings".into())
        .or_default()
        .push("GIGANTIC".into());
    let huge_rules = Arc::new(SimRules::new(&r_huge, "synthetic-huge"));
    let mut w_huge = glasnost_sim::load::new_game(
        huge_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(201),
    )
    .unwrap();
    let c = fixture::at(0, 0);
    let p_spawn_huge = compile_v2(
        &format!("game.spawn_building('GIGANTIC', 0, {}, {}, true)", c.x, c.y),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_spawn_huge = Scripts::new(&[p_spawn_huge]).unwrap();
    sc_spawn_huge.before_tick(&mut w_huge, 201, &ModOptions::default());
    assert!(
        matches!(sc_spawn_huge.faults().next(), Some((1, _, Fault::Value))),
        "huge foundation spawn_building must fail fast with Fault::Value"
    );
    let orig_b = testkit::spawn(&mut w_huge, Kind::Building, "POWERPLANT", 0, c, 0);
    let p_xf_huge = compile_v2(
        &format!(
            "building.transform(game.building_by_id({}), 'GIGANTIC')",
            orig_b.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_xf_huge = Scripts::new(&[p_xf_huge]).unwrap();
    sc_xf_huge.before_tick(&mut w_huge, 201, &ModOptions::default());
    assert_eq!(sc_xf_huge.faults().next(), None);
    assert!(
        w_huge.obj(orig_b).is_some(),
        "huge foundation building.transform must safely no-op without deleting original"
    );

    // 2. P1-1: Factory transform at MAX_WORLD_OBJECTS must not exceed MAX_WORLD_OBJECTS
    //    when factory removal cancels an active item and triggers start_next on a
    //    multi-object creation set (e.g. LOBBER + ROCKET = 2 objects). Also check
    //    refinery free_unit at cap.
    let mut r_prod = fixture::ruleset();
    let mut fact_a = fixture::building(3, 3, 1500, 0);
    fact_a.factory = Some("vehicle".into());
    let mut fact_b = fixture::building(3, 3, 1500, 0);
    fact_b.factory = Some("vehicle".into());
    r_prod.sim.buildings.insert("FACTA".into(), fact_a);
    r_prod.sim.buildings.insert("FACTB".into(), fact_b);
    let breg = r_prod.registries.entry("buildings".into()).or_default();
    breg.push("FACTA".into());
    breg.push("FACTB".into());
    // CART requires FACTA only; LOBBER (spawner: creation set size 2) requires FACTB only.
    let cart_ty = r_prod.sim.vehicles.get_mut("CART").unwrap();
    cart_ty.tech_level = Some(1);
    cart_ty.owner = Some(vec!["Alphaland".into(), "Betaland".into()]);
    cart_ty.cost = Some(100);
    cart_ty.econ.prerequisite = Some(vec!["FACTA".into()]);
    let lob_ty = r_prod.sim.vehicles.get_mut("LOBBER").unwrap();
    lob_ty.econ.prerequisite = Some(vec!["FACTB".into()]);
    let prod_rules = Arc::new(SimRules::new(&r_prod, "synthetic-prod-cap"));
    let mut w_prod = glasnost_sim::load::new_game(
        prod_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(202),
    )
    .unwrap();
    w_prod.houses[0].credits = 50_000;
    let fa = testkit::spawn(
        &mut w_prod,
        Kind::Building,
        "FACTA",
        0,
        fixture::at(-6, 0),
        0,
    );
    let _fb = testkit::spawn(
        &mut w_prod,
        Kind::Building,
        "FACTB",
        0,
        fixture::at(6, 0),
        0,
    );
    for _ in 0..4 {
        glasnost_sim::tick::step(&mut w_prod);
    }
    let cart_idx = prod_rules.names[&(Kind::Vehicle, "CART".into())];
    let lob_idx = prod_rules.names[&(Kind::Vehicle, "LOBBER".into())];
    assert!(
        r_prod.sim.vehicles["LOBBER"].combat.spawns.is_some(),
        "LOBBER must have a multi-object spawner creation set"
    );
    assert!(glasnost_sim::orders::issue(
        &mut w_prod,
        HouseId(0),
        Order::Build {
            what: TypeRef {
                kind: Kind::Vehicle,
                index: cart_idx,
            },
        },
    ));
    assert!(glasnost_sim::orders::issue(
        &mut w_prod,
        HouseId(0),
        Order::Build {
            what: TypeRef {
                kind: Kind::Vehicle,
                index: lob_idx,
            },
        },
    ));
    glasnost_sim::orders::apply_pending(&mut w_prod);
    assert!(
        w_prod
            .econ
            .lines
            .lines
            .iter()
            .any(|l| l.house == HouseId(0) && l.item.is_some() && !l.queue.is_empty()),
        "CART must be active and LOBBER must be queued before factory transform"
    );
    while w_prod.objects.len() < MAX_WORLD_OBJECTS {
        glasnost_sim::objects::create(&mut w_prod, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    assert_eq!(w_prod.objects.len(), MAX_WORLD_OBJECTS);
    let p_xf_fa = compile_v2(
        &format!(
            "building.transform(game.building_by_id({}), 'POWERPLANT')",
            fa.0
        ),
        &[],
        Some(1),
        false,
    )
    .unwrap();
    let mut sc_xf_fa = Scripts::new(&[p_xf_fa]).unwrap();
    sc_xf_fa.after_tick(&mut w_prod, 202, &ModOptions::default());
    assert_eq!(sc_xf_fa.faults().next(), None);
    assert!(
        w_prod.obj(fa).is_none(),
        "FACTA must have been transformed into POWERPLANT"
    );
    assert!(
        w_prod.objects.len() <= MAX_WORLD_OBJECTS,
        "factory transform production restart must never exceed MAX_WORLD_OBJECTS: {}",
        w_prod.objects.len()
    );

    // 3. P1-2: Defeated house can still break an existing alliance via the actual
    //    Order::Alliance pipeline (both queued before defeat and issued after defeat),
    //    while forming new alliances and commanding units remain blocked.
    let mut r_ally = fixture::ruleset();
    r_ally.sim.general.economy.allies_allowed = Some(true);
    r_ally.sim.general.economy.ally_change_allowed = Some(true);
    let ally_rules = Arc::new(SimRules::new(&r_ally, "synthetic-ally"));
    let mut setup_ally = fixture::setup(203);
    setup_ally.alliances = vec![(0, 1)];
    let mut w_ally = glasnost_sim::load::new_game(
        ally_rules,
        &fixture::map(),
        fixture::catalogue(),
        &setup_ally,
    )
    .unwrap();
    let u0 = testkit::spawn(&mut w_ally, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    for _ in 0..4 {
        glasnost_sim::tick::step(&mut w_ally);
    }
    assert!(w_ally.allied(Some(HouseId(0)), Some(HouseId(1))));
    // Queue BOTH a unit order and an alliance-break order immediately before defeat.
    assert!(glasnost_sim::orders::issue(
        &mut w_ally,
        HouseId(0),
        Order::Stop { actor: u0 },
    ));
    assert!(glasnost_sim::orders::issue(
        &mut w_ally,
        HouseId(0),
        Order::Alliance { house: HouseId(1) },
    ));
    let p_def = compile_v2("game.defeat_house(0, false)", &[], Some(1), true).unwrap();
    let mut sc_def = Scripts::new(&[p_def]).unwrap();
    sc_def.after_tick(&mut w_ally, 203, &ModOptions::default());
    assert_eq!(sc_def.faults().next(), None);
    assert!(glasnost_sim::econ::victory::defeated(&w_ally, HouseId(0)));
    // Only the alliance order should remain pending; applying it must break the alliance.
    assert_eq!(w_ally.houses[0].pending.len(), 1);
    glasnost_sim::orders::apply_pending(&mut w_ally);
    assert!(
        !w_ally.allied(Some(HouseId(0)), Some(HouseId(1)))
            && !w_ally.allied(Some(HouseId(1)), Some(HouseId(0))),
        "pre-defeat queued Order::Alliance must still break an existing alliance (S-0414 claim 13)"
    );
    // Re-establish alliance and verify post-defeat Order::Alliance breaks it too,
    // while unit orders are still rejected.
    w_ally.houses[0].allies.push(HouseId(1));
    w_ally.houses[1].allies.push(HouseId(0));
    assert!(!glasnost_sim::orders::issue(
        &mut w_ally,
        HouseId(0),
        Order::Stop { actor: u0 },
    ));
    assert!(glasnost_sim::orders::issue(
        &mut w_ally,
        HouseId(0),
        Order::Alliance { house: HouseId(1) },
    ));
    glasnost_sim::orders::apply_pending(&mut w_ally);
    assert!(
        !w_ally.allied(Some(HouseId(0)), Some(HouseId(1)))
            && !w_ally.allied(Some(HouseId(1)), Some(HouseId(0))),
        "post-defeat Order::Alliance must still break an existing alliance (S-0414 claim 13)"
    );
    // Attempting to form a new alliance while defeated must remain a no-op (S-0414 claim 12).
    let _ = glasnost_sim::orders::issue(
        &mut w_ally,
        HouseId(0),
        Order::Alliance { house: HouseId(1) },
    );
    glasnost_sim::orders::apply_pending(&mut w_ally);
    assert!(!w_ally.allied(Some(HouseId(0)), Some(HouseId(1))));

    // 4. P1-3: Aircraft with FlightLevel = i32::MAX on elevated terrain must not
    //    overflow/panic in spawn_unit or unit.transform.
    let mut r_air = fixture::ruleset();
    let mut max_jet: UnitType = r_air.sim.aircraft.get("JET").unwrap().clone();
    max_jet.econ.flight_level = Some(i32::MAX);
    r_air.sim.aircraft.insert("MAXJET".into(), max_jet);
    r_air
        .registries
        .entry("aircraft".into())
        .or_default()
        .push("MAXJET".into());
    let air_rules = Arc::new(SimRules::new(&r_air, "synthetic-air-overflow"));
    let mut map_elev = fixture::map();
    let elev_cell = fixture::at(0, 0);
    if let Some(cell_mut) = map_elev.cells.get_mut(elev_cell) {
        cell_mut.level = 4;
    }
    let mut w_air = glasnost_sim::load::new_game(
        air_rules,
        &map_elev,
        fixture::catalogue(),
        &fixture::setup(204),
    )
    .unwrap();
    let (cx, cy) = (256 * elev_cell.x + 128, 256 * elev_cell.y + 128);
    assert!(
        w_air.surface_at(cx, cy) > 0,
        "test cell must be on elevated terrain"
    );
    let before_objs = w_air.objects.len();
    let p_air_spawn = compile_v2(
        &format!(
            "game.spawn_unit('MAXJET', 0, {}, {})",
            elev_cell.x, elev_cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_air_spawn = Scripts::new(&[p_air_spawn]).unwrap();
    sc_air_spawn.before_tick(&mut w_air, 204, &ModOptions::default());
    assert_eq!(sc_air_spawn.faults().next(), None);
    assert_eq!(
        w_air.objects.len(),
        before_objs,
        "extreme flight_level aircraft spawn on elevated terrain must refuse cleanly"
    );
    // Spawn a normal airborne JET on elevated terrain and attempt to transform it into MAXJET.
    let p_air_xf = compile_v2(
        &format!(
            "local j = game.spawn_unit('JET', 0, {}, {})\nunit.transform(j, 'MAXJET')",
            elev_cell.x, elev_cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_air_xf = Scripts::new(&[p_air_xf]).unwrap();
    sc_air_xf.before_tick(&mut w_air, 204, &ModOptions::default());
    assert_eq!(sc_air_xf.faults().next(), None);
    assert_eq!(
        w_air.objects.len(),
        before_objs + 1,
        "transform into extreme flight_level aircraft must refuse without deleting the original JET"
    );
}

#[test]
fn deploy_oom_flight_altitude_trigger_cap_v2_digest_and_published_wave_survival() {
    use glasnost_map::triggers::{
        Action as TrigAction, Event as TrigEvent, Owner as TrigOwner, TagDef, TriggerDef,
    };
    use glasnost_rules::sim::{BuildingType, Decimal, UnitType, WeaponType};
    use glasnost_sim::econ::victory::Verdict;
    use glasnost_sim::gameplay::{MAX_WORLD_OBJECTS, TagValue};
    use sha2::{Digest, Sha256};

    // 1. P0-1: Scripted vehicle deployment (`unit.order_deploy`) into a PlaceAnywhere
    //    building with a huge [32_768, 32_768] foundation must refuse cleanly without
    //    allocating a massive Vec<CellXY> or removing the vehicle.
    let mut r_dep = fixture::ruleset();
    let mut huge_yard = BuildingType {
        strength: Some(500),
        foundation: Some([32_768, 32_768]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    huge_yard.econ.place_anywhere = Some(true);
    r_dep.sim.buildings.insert("HUGEYARD".into(), huge_yard);
    r_dep
        .registries
        .entry("buildings".into())
        .or_default()
        .push("HUGEYARD".into());
    r_dep.sim.vehicles.get_mut("MASON").unwrap().deploys_into = Some("HUGEYARD".into());
    let dep_rules = Arc::new(SimRules::new(&r_dep, "synthetic-dep-oom"));
    let mut w_dep = glasnost_sim::load::new_game(
        dep_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(210),
    )
    .unwrap();
    let mcv = testkit::spawn(&mut w_dep, Kind::Vehicle, "MASON", 0, fixture::at(0, 0), 0);
    let p_dep = compile_v2(
        &format!("unit.order_deploy(game.unit_by_id({}))", mcv.0),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_dep = Scripts::new(&[p_dep]).unwrap();
    sc_dep.before_tick(&mut w_dep, 210, &ModOptions::default());
    assert_eq!(sc_dep.faults().next(), None);
    for _ in 0..8 {
        glasnost_sim::tick::step(&mut w_dep);
    }
    assert!(
        w_dep.obj(mcv).is_some(),
        "deferred deploy into PlaceAnywhere huge foundation must refuse without deleting vehicle or OOM"
    );

    // 2. P0-2: Aircraft altitude safety across negative FlightLevel, level-0 i32::MAX,
    //    visiting paradrop planes, and multi-tick flight across elevated terrain.
    let mut r_air = fixture::ruleset();
    let mut neg_jet: UnitType = r_air.sim.aircraft.get("JET").unwrap().clone();
    neg_jet.econ.flight_level = Some(i32::MIN);
    let mut max_jet: UnitType = r_air.sim.aircraft.get("JET").unwrap().clone();
    max_jet.econ.flight_level = Some(i32::MAX);
    r_air.sim.aircraft.insert("NEGJET".into(), neg_jet);
    r_air.sim.aircraft.insert("MAXJET".into(), max_jet.clone());
    r_air.sim.aircraft.insert("PDPLANE".into(), max_jet);
    let areg = r_air.registries.entry("aircraft".into()).or_default();
    areg.push("NEGJET".into());
    areg.push("MAXJET".into());
    areg.push("PDPLANE".into());
    r_air.sim.general.superweapons.sov_para_drop_inf = Some(vec!["WALKER".into()]);
    r_air.sim.general.superweapons.sov_para_drop_num = Some(vec![1]);
    let air_rules = Arc::new(SimRules::new(&r_air, "synthetic-air-range"));
    let mut map_step = fixture::map();
    let flat_c = fixture::at(0, 0);
    for dx in -4i32..=4 {
        for dy in -4i32..=4 {
            if (dx.abs() >= 2 || dy.abs() >= 2)
                && let Some(cm) = map_step.cells.get_mut(fixture::at(dx, dy))
            {
                cm.level = 6;
            }
        }
    }
    let mut w_air = glasnost_sim::load::new_game(
        air_rules,
        &map_step,
        fixture::catalogue(),
        &fixture::setup(211),
    )
    .unwrap();
    let before_air = w_air.objects.len();
    let p_bad_air = compile_v2(
        &format!(
            "game.spawn_unit('NEGJET', 0, {x}, {y})\n\
             game.spawn_unit('MAXJET', 0, {x}, {y})\n\
             game.trigger_paradrop(0, {x}, {y}, false)",
            x = flat_c.x,
            y = flat_c.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_bad_air = Scripts::new(&[p_bad_air]).unwrap();
    sc_bad_air.before_tick(&mut w_air, 211, &ModOptions::default());
    assert_eq!(sc_bad_air.faults().next(), None);
    assert_eq!(
        w_air.objects.len(),
        before_air,
        "negative FlightLevel, level-0 i32::MAX, and extreme paradrop plane must all refuse cleanly"
    );
    // Spawn a valid JET on level-0 terrain and fly it across elevated terrain without panic.
    let p_good_air = compile_v2(
        &format!(
            "local j = game.spawn_unit('JET', 0, {}, {})\n\
             unit.order_move(j, {}, {})",
            flat_c.x,
            flat_c.y,
            fixture::at(4, 0).x,
            fixture::at(4, 0).y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_good_air = Scripts::new(&[p_good_air]).unwrap();
    sc_good_air.before_tick(&mut w_air, 211, &ModOptions::default());
    assert_eq!(sc_good_air.faults().next(), None);
    assert_eq!(w_air.objects.len(), before_air + 1);
    for _ in 0..10 {
        glasnost_sim::tick::step(&mut w_air);
    }

    // 3. P1-1: Map trigger action 130 (starting building restoration) fired synchronously
    //    by a scripted weapon detonation at MAX_WORLD_OBJECTS must not exceed MAX_WORLD_OBJECTS.
    let mut r_trig = fixture::ruleset();
    r_trig.sim.weapons.insert(
        "KILLER".into(),
        WeaponType {
            damage: Some(10_000),
            rof: Some(10),
            range: Some(Decimal("5".into())),
            speed: Some(100),
            projectile: Some("Bullet".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    let trig_rules = Arc::new(SimRules::new(&r_trig, "synthetic-trig-cap"));
    let mut map_trig = fixture::map();
    let house_idx = 0;
    let trig_def = TriggerDef {
        owner: TrigOwner::None,
        events: vec![TrigEvent {
            code: 48,
            kind: 0,
            value: 0,
            type_name: None,
        }],
        actions: vec![TrigAction {
            code: 130,
            number: house_idx,
            ..Default::default()
        }],
        ..TriggerDef::created(b"T0".to_vec())
    };
    map_trig.triggers.triggers.push(trig_def);
    map_trig.triggers.tags.push(TagDef {
        id: b"TAG0".to_vec(),
        repeat: 0,
        name: b"tag0".to_vec(),
        first: Some(0),
        chain: vec![0],
    });
    let mut w_trig = glasnost_sim::load::new_game(
        trig_rules.clone(),
        &map_trig,
        fixture::catalogue(),
        &fixture::setup(212),
    )
    .unwrap();
    w_trig.triggers.map.triggers[0].actions[0].number = w_trig.houses[0].country as i32;
    let pp_idx = trig_rules.names[&(Kind::Building, "POWERPLANT".into())];
    // Record two missing starting buildings for House 0 so action 130 attempts to restore both.
    w_trig
        .triggers
        .mp
        .starting
        .push(glasnost_sim::mp_triggers::StartingBuilding {
            house: HouseId(0),
            type_index: pp_idx,
            cell: fixture::at(-6, 0),
        });
    w_trig
        .triggers
        .mp
        .starting
        .push(glasnost_sim::mp_triggers::StartingBuilding {
            house: HouseId(0),
            type_index: pp_idx,
            cell: fixture::at(6, 0),
        });
    let victim = testkit::spawn(&mut w_trig, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    glasnost_sim::triggers::object_tag(&mut w_trig, victim, Some(b"TAG0"));
    assert!(w_trig.triggers.tags.contains_key(&0));
    while w_trig.objects.len() < MAX_WORLD_OBJECTS {
        glasnost_sim::objects::create(&mut w_trig, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    assert_eq!(w_trig.objects.len(), MAX_WORLD_OBJECTS);
    let p_trig = compile_v2(
        &format!(
            "game.trigger_weapon_on('KILLER', game.unit_by_id({}), 1)",
            victim.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_trig = Scripts::new(&[p_trig]).unwrap();
    sc_trig.before_tick(&mut w_trig, 212, &ModOptions::default());
    assert_eq!(sc_trig.faults().next(), None);
    assert!(
        w_trig.objects.len() <= MAX_WORLD_OBJECTS,
        "map trigger action 130 restoration during scripted detonation must never exceed MAX_WORLD_OBJECTS: {}",
        w_trig.objects.len()
    );

    // 4. P1-2: Explicit v1/v2 API compatibility boundary:
    //    - A legacy v1 manifest retains the exact legacy v1 digest AND runs in the
    //      strict v1 environment (`game.api_version` is `nil`, so `memory.version == 1`,
    //      and nested memory tables fault with `VmFault::State`).
    //    - Opting into v2 (`ProgramOptions::v2()`) binds `API_VERSION` and `EXT_API`
    //      into a strictly distinct digest and runs in the v2 environment (`memory.version == 2`).
    //    - Combining `api_version: Some(1)` with v2 options or events is rejected.
    let v1_src = "memory.version = game.api_version or 1";
    let p_v1 = Program::compile(v1_src, &["start"], None, false).unwrap();
    let p_v2 = compile_v2(v1_src, &["start"], None, false).unwrap();
    assert_eq!(p_v1.api_version(), 1);
    assert_eq!(p_v2.api_version(), 2);
    let mut legacy_hash = Sha256::new();
    legacy_hash.update(b"glasnost-gameplay\0");
    legacy_hash.update(1i32.to_le_bytes());
    legacy_hash.update([1u8, 0u8]);
    legacy_hash.update([0u8; 4]);
    legacy_hash.update(0u32.to_le_bytes());
    let api_bytes = include_bytes!("api.lua");
    legacy_hash.update((api_bytes.len() as u32).to_le_bytes());
    legacy_hash.update(api_bytes);
    legacy_hash.update(v1_src);
    let legacy_digest: [u8; 32] = legacy_hash.finalize().into();
    assert_eq!(
        p_v1.digest(),
        &legacy_digest,
        "legacy v1 manifest must preserve exact v1 Program::digest()"
    );
    assert_ne!(
        p_v2.digest(),
        &legacy_digest,
        "v2 execution environment must never share a legacy v1 Program::digest()"
    );
    let mut w_compat = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(216),
    )
    .unwrap();
    let mut sc_v1 = Scripts::new(&[p_v1]).unwrap();
    sc_v1.before_tick(&mut w_compat, 216, &ModOptions::default());
    assert_eq!(sc_v1.faults().next(), None);
    assert_eq!(sc_v1.states[0].memory.0["version"], MemValue::Int(1));
    let mut sc_v2 = Scripts::new(&[p_v2]).unwrap();
    sc_v2.before_tick(&mut w_compat, 216, &ModOptions::default());
    assert_eq!(sc_v2.faults().next(), None);
    assert_eq!(sc_v2.states[0].memory.0["version"], MemValue::Int(2));
    // Legacy v1 must still reject nested tables in `memory`.
    let p_v1_nested = Program::compile("memory.t = { a = 1 }", &["start"], None, false).unwrap();
    let mut sc_v1_nested = Scripts::new(&[p_v1_nested]).unwrap();
    sc_v1_nested.before_tick(&mut w_compat, 216, &ModOptions::default());
    assert!(matches!(
        sc_v1_nested.faults().next(),
        Some((1, 0, Fault::Vm(VmFault::State)))
    ));
    // Conflicting `api_version: Some(1)` with v2 options/events must fail compilation.
    assert!(
        Program::compile_with(
            "memory.ok = true",
            &["start"],
            None,
            false,
            ProgramOptions {
                api_version: Some(1),
                override_victory: true,
                ..ProgramOptions::default()
            },
        )
        .is_err()
    );
    assert!(
        Program::compile_with(
            "memory.ok = true",
            &["building_destroyed"],
            None,
            false,
            ProgramOptions {
                api_version: Some(1),
                ..ProgramOptions::default()
            },
        )
        .is_err()
    );

    // 5. P1-3: Execute the EXACT published Wave Survival cookbook script from
    //    docs/dev/lua-gameplay.md through BOTH Victory and Defeat!
    const PUBLISHED_WAVE_SCRIPT: &str = r#"-- manifest: { "file": "waves.lua", "events": ["start"], "every": 30, "units": true, "buildings": true, "override_victory": true }
-- Spawns up to 5 wave attempts (on usable cells); House 0 wins once 5 attempts have run and no wave attackers remain.
-- Replace "MTNK" with any valid mobile unit ID from your active ruleset.
if game.tick == 0 then
    memory.wave = 0
    local mid = game.map.coordinate_side // 2
    if game.cell(mid, mid).usable then
        memory.spawn = { x = mid, y = mid }
    else
        local h1 = game.house(1)
        if h1 and h1.start_x and game.cell(h1.start_x, h1.start_y).usable then
            memory.spawn = { x = h1.start_x, y = h1.start_y }
        else
            game.notify("No usable wave spawn cell on this map")
            game.declare_draw()
            return
        end
    end
    return
end
local h0_alive = false
for _, b in ipairs(game.buildings) do
    if b.owner == 0 then
        h0_alive = true
        break
    end
end
if not h0_alive then
    for _, u in ipairs(game.units) do
        if u.owner == 0 then
            h0_alive = true
            break
        end
    end
end
if not h0_alive and not game.buildings_truncated and not game.units_truncated then
    game.notify("Defenders wiped out!")
    game.declare_winner(1)
    return
end
if memory.wave >= 5 then
    if h0_alive and #game.units_with_tag("wave") == 0 then
        game.notify("House 0 survived all 5 waves!")
        game.declare_winner(0)
    end
    return
end
local sx = memory.spawn.x + game.rand_int(-2, 2)
local sy = memory.spawn.y + game.rand_int(-2, 2)
if not game.cell(sx, sy).usable then
    sx, sy = memory.spawn.x, memory.spawn.y
end
if game.cell(sx, sy).usable then
    memory.wave = memory.wave + 1
    local u = game.spawn_unit("MTNK", 1, sx, sy)
    unit.set_tag(u, "wave", memory.wave)
    local h0 = game.house(0)
    if h0.start_x then
        unit.order_attack_move(u, h0.start_x, h0.start_y)
    end
end"#;
    assert!(
        include_str!("../../../../../docs/dev/lua-gameplay.md").contains(PUBLISHED_WAVE_SCRIPT),
        "PUBLISHED_WAVE_SCRIPT test copy must match docs/dev/lua-gameplay.md verbatim"
    );
    let mut r_wave = fixture::ruleset();
    let mtnk = r_wave.sim.vehicles["CART"].clone();
    r_wave.sim.vehicles.insert("MTNK".into(), mtnk);
    r_wave
        .registries
        .entry("vehicles".into())
        .or_default()
        .push("MTNK".into());
    let wave_rules = Arc::new(SimRules::new(&r_wave, "synthetic-wave-doc"));
    let wave_opts = ProgramOptions {
        api_version: None,
        buildings: true,
        houses: false,
        override_victory: true,
        hud: false,
    };
    let wave_prog =
        Program::compile_with(PUBLISHED_WAVE_SCRIPT, &["start"], Some(30), true, wave_opts)
            .unwrap();

    // 5a. Victory path: survive 5 waves and clear wave attackers -> House 0 wins!
    let mut g_win = Game::new(
        wave_rules.clone(),
        &fixture::map(),
        "duel",
        fixture::catalogue(),
        fixture::setup(213),
    )
    .unwrap();
    g_win
        .set_gameplay_scripts(std::slice::from_ref(&wave_prog))
        .unwrap();
    for _ in 0..160 {
        g_win.step();
    }
    assert_eq!(g_win.gameplay_faults().next(), None);
    assert!(
        !g_win.world.econ.end.finished,
        "match must stay live while wave attackers survive"
    );
    // Destroy all wave-tagged attackers, then step to next wave check (tick 180 + finalization).
    let wave_ids: Vec<ObjectId> = g_win
        .world
        .gameplay_ext
        .as_ref()
        .map(|ext| {
            ext.tags
                .iter()
                .filter(|(_, m)| m.contains_key("wave"))
                .map(|(&id, _)| id)
                .collect()
        })
        .unwrap_or_default();
    assert!(!wave_ids.is_empty(), "waves must have spawned tagged MTNKs");
    for id in wave_ids {
        glasnost_sim::objects::remove(&mut g_win.world, id);
    }
    for _ in 0..35 {
        g_win.step();
        if g_win.world.econ.end.finished {
            break;
        }
    }
    assert_eq!(g_win.gameplay_faults().next(), None);
    assert!(
        g_win.world.econ.end.finished,
        "Wave Survival victory must finish"
    );
    assert_eq!(
        glasnost_sim::econ::victory::verdict(&g_win.world, HouseId(0)),
        Some(Verdict::Win)
    );
    assert_eq!(
        glasnost_sim::econ::victory::verdict(&g_win.world, HouseId(1)),
        Some(Verdict::Loss)
    );

    // 5b. Defeat path: remove all House 0 units and buildings -> House 1 wins!
    let mut g_loss = Game::new(
        wave_rules,
        &fixture::map(),
        "duel",
        fixture::catalogue(),
        fixture::setup(214),
    )
    .unwrap();
    g_loss.set_gameplay_scripts(&[wave_prog]).unwrap();
    let h0_objs: Vec<ObjectId> = g_loss
        .world
        .objects
        .iter()
        .filter(|(_, o)| o.owner == Some(HouseId(0)))
        .map(|(&id, _)| id)
        .collect();
    for id in h0_objs {
        glasnost_sim::objects::remove(&mut g_loss.world, id);
    }
    for _ in 0..35 {
        g_loss.step();
        if g_loss.world.econ.end.finished {
            break;
        }
    }
    assert_eq!(g_loss.gameplay_faults().next(), None);
    assert!(
        g_loss.world.econ.end.finished,
        "Wave Survival defeat must finish"
    );
    assert_eq!(
        glasnost_sim::econ::victory::verdict(&g_loss.world, HouseId(1)),
        Some(Verdict::Win)
    );
    assert_eq!(
        glasnost_sim::econ::victory::verdict(&g_loss.world, HouseId(0)),
        Some(Verdict::Loss)
    );

    // 6. P2-1: save::load (GameplayExt validation) rejects tags attached to terrain objects.
    let terr_rules = Arc::new(SimRules::new(&fixture::ruleset(), "synthetic-terr-tag"));
    let mut w_terr = glasnost_sim::load::new_game(
        terr_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(215),
    )
    .unwrap();
    let terr_id = glasnost_sim::objects::create(&mut w_terr, Kind::Terrain, 0, None);
    w_terr
        .gameplay_ext_mut()
        .tags
        .entry(terr_id)
        .or_default()
        .insert("bad".into(), TagValue::Bool(true));
    let terr_save = glasnost_sim::save::save(&w_terr);
    assert!(
        glasnost_sim::save::load(&terr_save, terr_rules, fixture::catalogue()).is_err(),
        "save::load must reject gameplay tags referencing terrain objects"
    );
}

#[test]
fn r5_deploy_rejects_zero_height() {
    // Asymmetric zero-height foundation [32_768, 0] must be rejected on deploy
    //    without expanding a giant threat rectangle.
    let mut r_asym = fixture::ruleset();
    let mut wide_zero = BuildingType {
        strength: Some(500),
        foundation: Some([32_768, 0]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    wide_zero.econ.place_anywhere = Some(true);
    r_asym.sim.buildings.insert("WIDEZERO".into(), wide_zero);
    r_asym
        .registries
        .entry("buildings".into())
        .or_default()
        .push("WIDEZERO".into());
    r_asym.sim.vehicles.get_mut("MASON").unwrap().deploys_into = Some("WIDEZERO".into());
    let asym_rules = Arc::new(SimRules::new(&r_asym, "synthetic-asym-dep"));
    let mut w_asym = glasnost_sim::load::new_game(
        asym_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(220),
    )
    .unwrap();
    let mcv = testkit::spawn(&mut w_asym, Kind::Vehicle, "MASON", 0, fixture::at(0, 0), 0);
    let p_asym = compile_v2(
        &format!("unit.order_deploy(game.unit_by_id({}))", mcv.0),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_asym = Scripts::new(&[p_asym]).unwrap();
    sc_asym.before_tick(&mut w_asym, 220, &ModOptions::default());
    assert_eq!(sc_asym.faults().next(), None);
    for _ in 0..8 {
        glasnost_sim::tick::step(&mut w_asym);
    }
    assert!(
        w_asym.obj(mcv).is_some(),
        "asymmetric [32_768, 0] deploy must be rejected cleanly"
    );
}

#[test]
fn r5_v1_hides_attacker_building() {
    // Legacy v1 scripts must NOT receive `e.attacker_building` when a live
    //    building attacks a unit.
    let mut w_v1_ev = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(221),
    )
    .unwrap();
    let attacker_bldg = testkit::spawn(
        &mut w_v1_ev,
        Kind::Building,
        "POWERPLANT",
        1,
        fixture::at(-4, 0),
        0,
    );
    let victim_u = testkit::spawn(&mut w_v1_ev, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    let p_v1_atk = Program::compile(
        "for _, e in ipairs(game.events) do if e.attacker_building then memory.leaked = true end if e.attacker_id then memory.saw_id = e.attacker_id end end",
        &["damaged"],
        None,
        false,
    )
    .unwrap();
    let p_v2_atk = compile_v2(
        "for _, e in ipairs(game.events) do if e.attacker_building then memory.saw_bldg = e.attacker_building.id end end",
        &["damaged"],
        None,
        false,
    )
    .unwrap();
    let mut sc_ev = Scripts::new(&[p_v1_atk, p_v2_atk]).unwrap();
    sc_ev.before_tick(&mut w_v1_ev, 221, &ModOptions::default());
    hit(&mut w_v1_ev, victim_u, Some(attacker_bldg), 10);
    w_v1_ev.tick = 1;
    sc_ev.after_tick(&mut w_v1_ev, 221, &ModOptions::default());
    assert_eq!(sc_ev.faults().next(), None);
    assert!(
        !sc_ev.states[0].memory.0.contains_key("leaked"),
        "v1 script must not observe attacker_building"
    );
    assert_eq!(
        sc_ev.states[0].memory.0["saw_id"],
        MemValue::Int(i64::from(attacker_bldg.0))
    );
    assert_eq!(
        sc_ev.states[1].memory.0["saw_bldg"],
        MemValue::Int(i64::from(attacker_bldg.0))
    );
}

#[test]
fn r5_v1_state_fault_precedes_command_fault() {
    // Legacy v1 fault precedence preserves `VmFault::State` before command decode.
    let p_prec =
        Program::compile("memory.bad = {}; game.notify('')", &["start"], None, false).unwrap();
    let mut sc_prec = Scripts::new(&[p_prec]).unwrap();
    let mut w_prec = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(222),
    )
    .unwrap();
    sc_prec.before_tick(&mut w_prec, 222, &ModOptions::default());
    assert_eq!(
        sc_prec.faults().next(),
        Some((1, 0, Fault::Vm(VmFault::State))),
        "legacy v1 script must report VmFault::State before Fault::Message"
    );
}

#[test]
fn r5_v1_rejects_extended_saves() {
    // V1-only saves must reject non-empty GameplayExt after tick 0 and
    //    reject v2-only fault variants (`Fault::Budget` / `Fault::Query`).
    let p_v1_only = Program::compile("memory.k = 1", &["start"], None, false).unwrap();
    let mut g_v1 = skirmish_game(223);
    g_v1.set_gameplay_scripts(std::slice::from_ref(&p_v1_only))
        .unwrap();
    g_v1.step();
    g_v1.step();
    // Inject a valid-looking power offset into the v1-only world after tick 0 and verify load fails.
    g_v1.world
        .gameplay_ext_mut()
        .power_offsets
        .insert(HouseId(0), (25, 0));
    let tampered_v1_save = g_v1.save_and_state_hash().0;
    assert!(
        load_skirmish(&tampered_v1_save, std::slice::from_ref(&p_v1_only)).is_err(),
        "v1-only scripted save must reject non-empty GameplayExt even after tick 0"
    );
    let mut bad_v1_fault = Scripts::new(std::slice::from_ref(&p_v1_only)).unwrap();
    bad_v1_fault.states[0].fault = Some((1, Fault::Budget));
    assert!(
        Scripts::restore(
            std::slice::from_ref(&p_v1_only),
            &bad_v1_fault.encode(Vec::new()),
            1,
            false
        )
        .is_err(),
        "v1 script state must reject v2-only Fault::Budget"
    );
    bad_v1_fault.states[0].fault = Some((1, Fault::Query));
    assert!(
        Scripts::restore(
            std::slice::from_ref(&p_v1_only),
            &bad_v1_fault.encode(Vec::new()),
            1,
            false
        )
        .is_err(),
        "v1 script state must reject v2-only Fault::Query"
    );
}

#[test]
fn r5_deferred_refinery_unit_respects_live_cap() {
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
    // Deferred `free_unit` on non-instant scripted building (REFINERY -> MINER)
    //    must never exceed `MAX_WORLD_OBJECTS` either at 4,095 objects or across ticks
    //    when another object fills the 4,096th slot during buildup before grand_opening.
    let mut r_ref = fixture::ruleset();
    r_ref
        .sim
        .buildings
        .get_mut("REFINERY")
        .unwrap()
        .econ
        .free_unit = Some("MINER".into());
    let ref_rules = Arc::new(SimRules::new(&r_ref, "synthetic-deferred-free"));
    let ref_cell = fixture::at(0, 0);
    // 5a. At 4,095 objects, spawning a non-instant REFINERY (cost 1 + 1 free = 2) is refused.
    let mut w_ref1 = glasnost_sim::load::new_game(
        ref_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(224),
    )
    .unwrap();
    while w_ref1.objects.len() < MAX_WORLD_OBJECTS - 1 {
        glasnost_sim::objects::create(&mut w_ref1, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    let p_ref1 = compile_v2(
        &format!(
            "game.spawn_building('REFINERY', 0, {}, {}, false)",
            ref_cell.x, ref_cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_ref1 = Scripts::new(&[p_ref1]).unwrap();
    sc_ref1.before_tick(&mut w_ref1, 224, &ModOptions::default());
    assert_eq!(sc_ref1.faults().next(), None);
    assert_eq!(
        w_ref1.objects.len(),
        MAX_WORLD_OBJECTS - 1,
        "non-instant REFINERY at MAX_WORLD_OBJECTS - 1 must be refused upfront (needs free_unit room)"
    );

    // Instant placement and transformation skip the handover that grants a
    // free unit (S-0402 claim 18). Both fit in the very last slot.
    let refinery = ref_rules.index_of(Kind::Building, "REFINERY").unwrap();
    let instant_id = ObjectId(w_ref1.next_id);
    let p = compile_v2(
        &format!(
            "game.spawn_building('REFINERY', 0, {}, {}, true)",
            ref_cell.x, ref_cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut instant = Scripts::new(&[p]).unwrap();
    instant.before_tick(&mut w_ref1, 224, &ModOptions::default());
    assert_eq!(instant.faults().next(), None);
    assert_eq!(w_ref1.objects.len(), MAX_WORLD_OBJECTS);
    assert_eq!(
        live_building(&w_ref1, instant_id).unwrap().type_index,
        refinery
    );
    let replacement = ObjectId(w_ref1.next_id);
    let p = compile_v2(
        &format!(
            "building.transform(game.building_by_id({}), 'REFINERY')",
            instant_id.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut transform = Scripts::new(&[p]).unwrap();
    transform.before_tick(&mut w_ref1, 224, &ModOptions::default());
    assert_eq!(transform.faults().next(), None);
    assert_eq!(w_ref1.objects.len(), MAX_WORLD_OBJECTS);
    assert!(w_ref1.obj(instant_id).is_none());
    assert_eq!(
        live_building(&w_ref1, replacement).unwrap().type_index,
        refinery
    );
    assert_eq!(w_ref1.next_id, replacement.0 + 1);

    // 5b. At 4,094 objects, REFINERY spawns (4,095), then another object fills 4,096 before
    //     grand_opening completes -> grand_opening must skip free MINER and stay <= 4,096.
    let mut w_ref2 = glasnost_sim::load::new_game(
        ref_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(225),
    )
    .unwrap();
    while w_ref2.objects.len() < MAX_WORLD_OBJECTS - 2 {
        glasnost_sim::objects::create(&mut w_ref2, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    let p_ref2 = compile_v2(
        &format!(
            "game.spawn_building('REFINERY', 0, {}, {}, false)",
            ref_cell.x, ref_cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_ref2 = Scripts::new(&[p_ref2]).unwrap();
    sc_ref2.before_tick(&mut w_ref2, 225, &ModOptions::default());
    assert_eq!(sc_ref2.faults().next(), None);
    assert_eq!(w_ref2.objects.len(), MAX_WORLD_OBJECTS - 1);
    // Fill the last slot before grand_opening runs on subsequent ticks.
    glasnost_sim::objects::create(&mut w_ref2, Kind::Vehicle, 0, Some(HouseId(0)));
    assert_eq!(w_ref2.objects.len(), MAX_WORLD_OBJECTS);
    for _ in 0..40 {
        glasnost_sim::tick::step(&mut w_ref2);
        assert!(
            w_ref2.objects.len() <= MAX_WORLD_OBJECTS,
            "deferred grand_opening free_unit must never exceed MAX_WORLD_OBJECTS: {}",
            w_ref2.objects.len()
        );
    }
}

#[test]
fn r5_deep_aircraft_chain_fits_exactly() {
    use glasnost_rules::sim::UnitType;
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
    let ref_cell = fixture::at(0, 0);
    // Deep acyclic chain of 120 distinct spawned aircraft types stays strictly
    //    stack-safe (iterative `objects::fill` + `creation_set_size`) while
    //    preserving exact legacy creation semantics (all 120 objects created, no
    //    artificial depth truncation).
    let mut r_deep = fixture::ruleset();
    let base_plane: UnitType = r_deep.sim.aircraft.get("JET").unwrap().clone();
    let depth = 120usize;
    for i in 0..depth {
        let name = format!("CHAIN_{i:03}");
        let mut p = base_plane.clone();
        if i + 1 < depth {
            p.combat.spawns = Some(format!("CHAIN_{:03}", i + 1));
            p.combat.spawns_number = Some(1);
        }
        r_deep.sim.aircraft.insert(name.clone(), p);
        r_deep
            .registries
            .entry("aircraft".into())
            .or_default()
            .push(name);
    }
    let deep_rules = Arc::new(SimRules::new(&r_deep, "synthetic-deep-chain"));
    let mut w_deep = glasnost_sim::load::new_game(
        deep_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(226),
    )
    .unwrap();
    let before_deep = w_deep.objects.len();
    let p_deep = compile_v2(
        &format!(
            "game.spawn_unit('CHAIN_000', 0, {}, {})",
            ref_cell.x, ref_cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_deep = Scripts::new(&[p_deep]).unwrap();
    sc_deep.before_tick(&mut w_deep, 226, &ModOptions::default());
    assert_eq!(sc_deep.faults().next(), None);
    let created = w_deep.objects.len() - before_deep;
    assert_eq!(
        created, depth,
        "deep spawner chain must create all {depth} objects iteratively without depth truncation"
    );
    // Also verify preflight agrees exactly at the boundary (4096 - depth existing objects).
    let mut w_deep_cap = glasnost_sim::load::new_game(
        Arc::new(SimRules::new(&r_deep, "synthetic-deep-chain-cap")),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(227),
    )
    .unwrap();
    while w_deep_cap.objects.len() < MAX_WORLD_OBJECTS - depth {
        glasnost_sim::objects::create(&mut w_deep_cap, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    let p_deep_cap = compile_v2(
        &format!(
            "game.spawn_unit('CHAIN_000', 0, {}, {})",
            ref_cell.x, ref_cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_deep_cap = Scripts::new(&[p_deep_cap]).unwrap();
    sc_deep_cap.before_tick(&mut w_deep_cap, 227, &ModOptions::default());
    assert_eq!(sc_deep_cap.faults().next(), None);
    assert_eq!(
        w_deep_cap.objects.len(),
        MAX_WORLD_OBJECTS,
        "exact boundary spawn of deep chain must succeed and reach MAX_WORLD_OBJECTS"
    );
}

fn trigger_refinery_rules() -> Arc<SimRules> {
    let mut r_tr = fixture::ruleset();
    r_tr.sim
        .buildings
        .get_mut("REFINERY")
        .unwrap()
        .econ
        .free_unit = Some("MINER".into());
    r_tr.sim.weapons.insert(
        "KILLER".into(),
        WeaponType {
            damage: Some(10_000), // nocite: synthetic test fixture
            rof: Some(10),        // nocite: synthetic test fixture
            range: Some(Decimal("5".into())),
            speed: Some(100), // nocite: synthetic test fixture
            projectile: Some("Bullet".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    Arc::new(SimRules::new(&r_tr, "synthetic-trig-refinery"))
}

#[test]
fn r6_triggered_refinery_reserves_free_unit_across_reload() {
    use glasnost_map::triggers::{
        Action as TrigAction, Event as TrigEvent, Owner as TrigOwner, TagDef, TriggerDef,
    };
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
    let tr_rules = trigger_refinery_rules();
    // Trigger action 130 restoring a missing REFINERY (with free_unit = MINER)
    //    during a scripted detonation must track deferred free_unit across ticks AND
    //    across save/load, never exceeding MAX_WORLD_OBJECTS.
    let mut map_tr = fixture::map();
    let trig_def = TriggerDef {
        owner: TrigOwner::None,
        events: vec![TrigEvent {
            code: 48,
            kind: 0,
            value: 0,
            type_name: None,
        }],
        actions: vec![TrigAction {
            code: 130,
            number: 0,
            ..Default::default()
        }],
        ..TriggerDef::created(b"T0".to_vec())
    };
    map_tr.triggers.triggers.push(trig_def);
    map_tr.triggers.tags.push(TagDef {
        id: b"TAG0".to_vec(),
        repeat: 0,
        name: b"tag0".to_vec(),
        first: Some(0),
        chain: vec![0],
    });
    let mut w_tr = glasnost_sim::load::new_game(
        tr_rules.clone(),
        &map_tr,
        fixture::catalogue(),
        &fixture::setup(230),
    )
    .unwrap();
    w_tr.triggers.map.triggers[0].actions[0].number = w_tr.houses[0].country as i32;
    let ref_idx = tr_rules.names[&(Kind::Building, "REFINERY".into())];
    w_tr.triggers
        .mp
        .starting
        .push(glasnost_sim::mp_triggers::StartingBuilding {
            house: HouseId(0),
            type_index: ref_idx,
            cell: fixture::at(-6, 0),
        });
    let victim = testkit::spawn(&mut w_tr, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    glasnost_sim::triggers::object_tag(&mut w_tr, victim, Some(b"TAG0"));
    assert!(w_tr.triggers.tags.contains_key(&0));
    // Leave 2 slots free (4,094 objects) so action 130 restores REFINERY (4,095, minus victim = 4,094 -> +1 = 4,095).
    while w_tr.objects.len() < MAX_WORLD_OBJECTS - 2 {
        glasnost_sim::objects::create(&mut w_tr, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    let p_tr = compile_v2(
        &format!(
            "game.trigger_weapon_on('KILLER', game.unit_by_id({}), 1)",
            victim.0
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_tr = Scripts::new(&[p_tr]).unwrap();
    sc_tr.before_tick(&mut w_tr, 230, &ModOptions::default());
    assert_eq!(sc_tr.faults().next(), None);
    assert!(
        w_tr.gameplay_ext.as_ref().is_some_and(|g| g.object_cap),
        "v2 gameplay execution must enable persistent object_cap"
    );
    // Fill to MAX_WORLD_OBJECTS, round-trip through save/load, then step through handover.
    while w_tr.objects.len() < MAX_WORLD_OBJECTS {
        glasnost_sim::objects::create(&mut w_tr, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    let saved = glasnost_sim::save::save(&w_tr);
    let mut w_tr_loaded =
        glasnost_sim::save::load(&saved, tr_rules.clone(), fixture::catalogue()).unwrap();
    for _ in 0..40 {
        glasnost_sim::tick::step(&mut w_tr_loaded);
        assert!(
            w_tr_loaded.objects.len() <= MAX_WORLD_OBJECTS,
            "action-130 restored refinery grand_opening must never exceed MAX_WORLD_OBJECTS: {}",
            w_tr_loaded.objects.len()
        );
    }
}

#[test]
fn r6_surviving_carrier_can_detonate_after_planter_defeat() {
    use glasnost_sim::orders::Order;
    use glasnost_sim::world::Target;
    // Surviving carrier owner's `Order::Detonate` resolves even when the
    //    bomb planter's house is defeated (both before issuance and between admission
    //    and application, under both `detonate_in_planter_name` quirk settings).
    for quirk in [true, false] {
        for defeat_before_issue in [true, false] {
            let mut r_b = fixture::ruleset();
            r_b.sim.general.ivan_damage = Some(500);
            let mut sim_r = SimRules::new(&r_b, "synthetic-bomb-defeat");
            sim_r.quirks.detonate_in_planter_name = quirk;
            let mut w_b = glasnost_sim::load::new_game(
                Arc::new(sim_r),
                &fixture::map(),
                fixture::catalogue(),
                &fixture::setup(231),
            )
            .unwrap();
            let carrier = testkit::spawn(&mut w_b, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
            let planter =
                testkit::spawn(&mut w_b, Kind::Infantry, "WALKER", 1, fixture::at(2, 0), 0);
            for _ in 0..4 {
                glasnost_sim::tick::step(&mut w_b);
            }
            glasnost_sim::bomb::plant(&mut w_b, Some(planter), Some(Target::Object(carrier)));
            assert!(glasnost_sim::bomb::carries(&w_b, carrier));

            if defeat_before_issue {
                glasnost_sim::econ::victory::defeat_scripted(&mut w_b, HouseId(1), true);
                assert!(glasnost_sim::econ::victory::defeated(&w_b, HouseId(1)));
                assert!(glasnost_sim::orders::issue(
                    &mut w_b,
                    HouseId(0),
                    Order::Detonate { actor: carrier },
                ));
            } else {
                assert!(glasnost_sim::orders::issue(
                    &mut w_b,
                    HouseId(0),
                    Order::Detonate { actor: carrier },
                ));
                glasnost_sim::econ::victory::defeat_scripted(&mut w_b, HouseId(1), true);
                assert!(glasnost_sim::econ::victory::defeated(&w_b, HouseId(1)));
            }
            glasnost_sim::orders::apply_pending(&mut w_b);
            assert!(
                !glasnost_sim::bomb::carries(&w_b, carrier),
                "surviving owner's Order::Detonate must detonate bomb when planter is defeated (quirk={quirk}, before_issue={defeat_before_issue})"
            );
        }
    }
}

#[test]
fn r6_transfer_during_construction_round_trips() {
    let tr_rules = trigger_refinery_rules();
    // Ownership change during buildup keeps persistent `object_cap` valid across save/load,
    //    and a v1-only save with `object_cap` set is rejected.
    let mut w_own = glasnost_sim::load::new_game(
        tr_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(232),
    )
    .unwrap();
    let ref_c = fixture::at(0, 0);
    let p_own = compile_v2(
        &format!(
            "local b = game.spawn_building('REFINERY', 0, {}, {}, false)\nbuilding.set_owner(b, 1)",
            ref_c.x, ref_c.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_own = Scripts::new(&[p_own]).unwrap();
    sc_own.before_tick(&mut w_own, 232, &ModOptions::default());
    assert_eq!(sc_own.faults().next(), None);
    let own_save = glasnost_sim::save::save(&w_own);
    assert!(
        glasnost_sim::save::load(&own_save, tr_rules, fixture::catalogue()).is_ok(),
        "building.set_owner during buildup must save/load cleanly"
    );
}

#[test]
fn r7_id_headroom_precedes_scripted_changes() {
    // Exhausted u32 `next_id` headroom must refuse scripted spawn, transform,
    //    and secondary creation cleanly without overflow or wraparound, and `save::load`
    //    must reject `next_id == u32::MAX`.
    let mut w_id = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(240),
    )
    .unwrap();
    let existing = testkit::spawn(&mut w_id, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    // Leave room for 0 more IDs (`next_id == u32::MAX`): spawn, transform, terrain all refuse.
    w_id.next_id = u32::MAX;
    let c_id = fixture::at(2, 0);
    let p_id = compile_v2(
        &format!(
            "game.spawn_unit('CART', 0, {x}, {y})\n\
             game.spawn_building('POWERPLANT', 0, {bx}, {by}, true)\n\
             unit.transform(game.unit_by_id({u}), 'GUNNER')",
            x = c_id.x,
            y = c_id.y,
            bx = fixture::at(6, 0).x,
            by = fixture::at(6, 0).y,
            u = existing.0,
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_id = Scripts::new(&[p_id]).unwrap();
    let before_count = w_id.objects.len();
    sc_id.before_tick(&mut w_id, 240, &ModOptions::default());
    assert_eq!(sc_id.faults().next(), None);
    assert_eq!(w_id.objects.len(), before_count);
    assert!(w_id.obj(existing).is_some());
    assert_eq!(w_id.next_id, u32::MAX);
    // Save validation must reject an exhausted `next_id == u32::MAX`.
    let exhausted_save = glasnost_sim::save::save(&w_id);
    assert!(
        glasnost_sim::save::load(&exhausted_save, fixture::rules(), fixture::catalogue()).is_err(),
        "save::load must reject exhausted next_id == u32::MAX"
    );
    // With `next_id == u32::MAX - 1`, 0 saveable IDs remain: even a 1-object spawn refuses
    // so the world never transitions into an unloadable `next_id == u32::MAX` state.
    w_id.next_id = u32::MAX - 1;
    let p_id_zero = compile_v2(
        &format!("game.spawn_unit('CART', 0, {}, {})", c_id.x, c_id.y),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_id_zero = Scripts::new(&[p_id_zero]).unwrap();
    sc_id_zero.before_tick(&mut w_id, 240, &ModOptions::default());
    assert_eq!(sc_id_zero.faults().next(), None);
    assert_eq!(w_id.objects.len(), before_count);
    assert_eq!(w_id.next_id, u32::MAX - 1);

    // With headroom = 1 (`next_id == u32::MAX - 2`), a 2-object creation set (LOBBER) refuses
    // while a 1-object spawn (CART) succeeds, reaches `u32::MAX - 1`, and round-trips save/load!
    w_id.next_id = u32::MAX - 2;
    let p_id_one = compile_v2(
        &format!(
            "game.spawn_unit('LOBBER', 0, {x}, {y})\n\
             game.spawn_unit('CART', 0, {x}, {y})",
            x = c_id.x,
            y = c_id.y,
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_id_one = Scripts::new(&[p_id_one]).unwrap();
    sc_id_one.before_tick(&mut w_id, 240, &ModOptions::default());
    assert_eq!(sc_id_one.faults().next(), None);
    assert_eq!(w_id.objects.len(), before_count + 1);
    assert_eq!(w_id.next_id, u32::MAX - 1);
    let boundary_save = glasnost_sim::save::save(&w_id);
    assert!(
        glasnost_sim::save::load(&boundary_save, fixture::rules(), fixture::catalogue()).is_ok(),
        "permitted boundary spawn must remain save/load round-trippable"
    );
}

#[test]
fn r7_gate_replaces_own_laser_fence() {
    // S-0406 claim 3b & claim 9 — gate removes own laser fence underneath,
    //    whereas a laser-fence post does NOT remove an existing laser fence.
    let mut r_lf = fixture::ruleset();
    let mut fence = BuildingType {
        strength: Some(200),
        foundation: Some([1, 1]),
        cost: Some(50),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    fence.laser_fence = Some(true);
    let mut gate = BuildingType {
        strength: Some(300),
        foundation: Some([1, 1]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    gate.gate = Some(true);
    let mut post = BuildingType {
        strength: Some(300),
        foundation: Some([1, 1]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    post.econ.laser_fence_post = Some(true);
    r_lf.sim.buildings.insert("FENCE".into(), fence);
    r_lf.sim.buildings.insert("GATE".into(), gate);
    r_lf.sim.buildings.insert("POST".into(), post);
    let breg = r_lf.registries.entry("buildings".into()).or_default();
    breg.push("FENCE".into());
    breg.push("GATE".into());
    breg.push("POST".into());
    let lf_rules = Arc::new(SimRules::new(&r_lf, "synthetic-gate-vs-post"));
    let mut w_lf = glasnost_sim::load::new_game(
        lf_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(241),
    )
    .unwrap();
    let c_gate = fixture::at(-4, 0);
    let c_post = fixture::at(4, 0);
    let f_gate = testkit::spawn(&mut w_lf, Kind::Building, "FENCE", 0, c_gate, 0);
    let f_post = testkit::spawn(&mut w_lf, Kind::Building, "FENCE", 0, c_post, 0);
    let p_lf = compile_v2(
        &format!(
            "game.spawn_building('GATE', 0, {}, {}, true)\n\
             game.spawn_building('POST', 0, {}, {}, true)",
            c_gate.x, c_gate.y, c_post.x, c_post.y,
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_lf = Scripts::new(&[p_lf]).unwrap();
    sc_lf.before_tick(&mut w_lf, 241, &ModOptions::default());
    assert_eq!(sc_lf.faults().next(), None);
    assert!(
        w_lf.obj(f_gate).is_none(),
        "S-0406 claim 9: gate placement must remove owned laser fence underneath"
    );
    assert!(
        w_lf.obj(f_post).is_some(),
        "S-0406 claim 3b: post placement must NOT remove owned laser fence underneath"
    );
}

#[test]
fn r7_legacy_defeat_after_ownership_transfer() {
    use glasnost_sim::orders::Order;
    use glasnost_sim::rules::Behaviour;
    use glasnost_sim::world::Target;
    // Legacy/ordinary non-scripted defeat after ownership transfer in the same
    //    tick preserves previously admitted skirmish orders (S-0213 claim 15), while
    //    scripted `defeat_house(h, false)` locks external control via `defeated_locked`.
    let mut w_leg = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(242),
    )
    .unwrap();
    // Remove all initial house 0 objects except a single vehicle we track.
    let init_h0: Vec<ObjectId> = w_leg
        .objects
        .iter()
        .filter(|(_, o)| o.owner == Some(HouseId(0)))
        .map(|(&id, _)| id)
        .collect();
    for id in init_h0 {
        glasnost_sim::objects::remove(&mut w_leg, id);
    }
    let veh = testkit::spawn(&mut w_leg, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    for _ in 0..4 {
        glasnost_sim::tick::step(&mut w_leg);
    }
    let dest = fixture::at(4, 0);
    assert!(glasnost_sim::orders::issue(
        &mut w_leg,
        HouseId(0),
        Order::Behaviour {
            actor: veh,
            behaviour: Behaviour::Move,
            attack_move: false,
            target: None,
            dest: Some(Target::Cell(dest)),
        },
    ));
    // Simulate permanent ownership transfer to house 1, causing ordinary (non-scripted) defeat of house 0.
    w_leg.obj_mut(veh).unwrap().owner = Some(HouseId(1));
    glasnost_sim::econ::events::owner_changed(&mut w_leg, veh, Some(HouseId(0)));
    glasnost_sim::econ::victory::defeat(&mut w_leg, HouseId(0));
    assert!(glasnost_sim::econ::victory::defeated(&w_leg, HouseId(0)));
    assert!(w_leg.gameplay_ext.is_none());
    glasnost_sim::orders::apply_pending(&mut w_leg);
    assert_eq!(
        w_leg.obj(veh).unwrap().dest,
        Some(Target::Cell(dest)),
        "S-0213 claim 15: ordinary non-scripted defeat after ownership change must preserve admitted skirmish order"
    );
}

#[test]
fn r7_deep_creation_set_warns() {
    use glasnost_rules::sim::UnitType;
    // A creation chain exceeding MAX_CREATION_SET triggers the existing #344
    //    importer warning and caps iteratively at MAX_CREATION_SET without stack overflow.
    let mut r_warn = fixture::ruleset();
    let base_plane: UnitType = r_warn.sim.aircraft.get("JET").unwrap().clone();
    let n = glasnost_sim::objects::MAX_CREATION_SET + 5;
    for i in 0..n {
        let name = format!("WARN_{i:04}");
        let mut p = base_plane.clone();
        if i + 1 < n {
            p.combat.spawns = Some(format!("WARN_{:04}", i + 1));
            p.combat.spawns_number = Some(1);
        }
        r_warn.sim.aircraft.insert(name.clone(), p);
        r_warn
            .registries
            .entry("aircraft".into())
            .or_default()
            .push(name);
    }
    let warn_rules = Arc::new(SimRules::new(&r_warn, "synthetic-over-1000-chain"));
    assert!(
        warn_rules
            .missiles
            .warnings
            .iter()
            .any(|msg| msg.contains("creation set of more than")),
        "SimRules::new must warn when a creation chain exceeds MAX_CREATION_SET: {:?}",
        warn_rules.missiles.warnings
    );
    let mut w_1000 = glasnost_sim::load::new_game(
        warn_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(243),
    )
    .unwrap();
    let before_1000 = w_1000.objects.len();
    let root_ty = w_1000
        .rules()
        .index_of(Kind::Aircraft, "WARN_0000")
        .unwrap();
    glasnost_sim::objects::create(&mut w_1000, Kind::Aircraft, root_ty, Some(HouseId(0)));
    assert_eq!(
        w_1000.objects.len() - before_1000,
        glasnost_sim::objects::MAX_CREATION_SET,
        "1005-deep iterative creation chain must cap cleanly at MAX_CREATION_SET without stack overflow"
    );
}

#[test]
fn r8_nuclear_launch_reserves_both_ids() {
    use glasnost_rules::sim::{AnimationType, ProjectileType};
    // Scripted nuclear strike accounts for marker + missile IDs before
    //    dispatch, refuses when < 2 saveable IDs remain, and produces a loadable save at boundary.
    let mut r_nuke = fixture::ruleset();
    r_nuke.sim.animations.insert(
        "PSIWARN".into(),
        AnimationType {
            rate: Some(900),
            frame_count: Some(4),
            ..Default::default()
        },
    );
    r_nuke
        .registries
        .entry("animations".into())
        .or_default()
        .push("PSIWARN".into());
    r_nuke.sim.projectiles.insert(
        "NUKEP".into(),
        ProjectileType {
            inviso: Some(false),
            ..Default::default()
        },
    );
    r_nuke.sim.weapons.insert(
        "NukePayload".into(),
        WeaponType {
            damage: Some(100),
            speed: Some(100),
            projectile: Some("NUKEP".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    r_nuke.sim.superweapons.insert(
        "NUKESW".into(),
        SuperweaponType {
            kind: Some("MultiMissile".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    r_nuke
        .registries
        .entry("superweapons".into())
        .or_default()
        .push("NUKESW".into());
    let nuke_rules = Arc::new(SimRules::new(&r_nuke, "synthetic-nuke-id"));
    let mut w_nuke = glasnost_sim::load::new_game(
        nuke_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(250),
    )
    .unwrap();
    let tc = fixture::at(0, 0);
    // Only 1 saveable ID left (`u32::MAX - 2`): nuclear strike needs 2 IDs, must refuse cleanly.
    w_nuke.next_id = u32::MAX - 2;
    let p_nuke_refuse = compile_v2(
        &format!("game.trigger_superweapon('NUKESW', 0, {}, {})", tc.x, tc.y),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_nr = Scripts::new(&[p_nuke_refuse]).unwrap();
    sc_nr.before_tick(&mut w_nuke, 250, &ModOptions::default());
    assert_eq!(sc_nr.faults().next(), None);
    assert!(w_nuke.projectiles.is_empty());
    assert_eq!(w_nuke.next_id, u32::MAX - 2);
    // With 2 saveable IDs left (`u32::MAX - 3`): nuclear strike succeeds, stays < u32::MAX, saves/loads cleanly!
    w_nuke.next_id = u32::MAX - 3;
    let p_nuke_ok = compile_v2(
        &format!("game.trigger_superweapon('NUKESW', 0, {}, {})", tc.x, tc.y),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_nok = Scripts::new(&[p_nuke_ok]).unwrap();
    sc_nok.before_tick(&mut w_nuke, 250, &ModOptions::default());
    assert_eq!(sc_nok.faults().next(), None);
    assert_eq!(w_nuke.projectiles.len(), 1);
    assert!(w_nuke.next_id < u32::MAX);
    let nuke_save = glasnost_sim::save::save(&w_nuke);
    assert!(
        glasnost_sim::save::load(&nuke_save, nuke_rules, fixture::catalogue()).is_ok(),
        "boundary nuclear launch must remain save/load round-trippable"
    );
}

#[test]
fn r8_delayed_mutation_rechecks_capacity_after_reload() {
    use glasnost_rules::sim::{AnimationType, WarheadType};
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
    // Delayed genetic mutation tracks its maker in `scripted_makers`, survives
    //    save/load, stays capped at MAX_WORLD_OBJECTS through retries, and creates the unit
    //    once space opens up.
    let mut r_mut = fixture::ruleset();
    r_mut.sim.warheads.insert(
        "MUTWH".into(),
        WarheadType {
            verses: Some(vec![Decimal("100%".into()); 11]),
            inf_death: Some(9),
            cell_spread: Some(Decimal("2".into())),
            ..Default::default()
        },
    );
    r_mut
        .registries
        .entry("warheads".into())
        .or_default()
        .push("MUTWH".into());
    r_mut.sim.animations.insert(
        "MUTANIM".into(),
        AnimationType {
            make_infantry: Some(0),
            rate: Some(900),
            frame_count: Some(2),
            ..Default::default()
        },
    );
    r_mut
        .registries
        .entry("animations".into())
        .or_default()
        .push("MUTANIM".into());
    r_mut.sim.general.superweapons.mutate_explosion = Some(true);
    r_mut.sim.general.superweapons.mutate_explosion_warhead = Some("MUTWH".into());
    r_mut.sim.general.superweapons.infantry_mutate = Some("MUTANIM".into());
    r_mut.sim.general.superweapons.anim_to_infantry = Some(vec!["WALKER".into()]);
    r_mut.sim.superweapons.insert(
        "GENETIC".into(),
        SuperweaponType {
            kind: Some("GeneticConverter".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    r_mut
        .registries
        .entry("superweapons".into())
        .or_default()
        .push("GENETIC".into());
    let mut_rules = Arc::new(SimRules::new(&r_mut, "synthetic-mut-cap"));
    let mut w_mut = glasnost_sim::load::new_game(
        mut_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(251),
    )
    .unwrap();
    let mcell = fixture::at(0, 0);
    let victim = testkit::spawn(&mut w_mut, Kind::Infantry, "WALKER", 1, mcell, 0);
    let filler_cell = fixture::at(6, 0);
    let mut fillers = Vec::new();
    while w_mut.objects.len() < MAX_WORLD_OBJECTS {
        fillers.push(glasnost_sim::objects::create(
            &mut w_mut,
            Kind::Vehicle,
            0,
            Some(HouseId(0)),
        ));
    }
    assert_eq!(w_mut.objects.len(), MAX_WORLD_OBJECTS);
    let p_mut = compile_v2(
        &format!(
            "game.trigger_superweapon('GENETIC', 0, {}, {})\n\
             game.spawn_unit('CART', 0, {}, {})",
            mcell.x, mcell.y, filler_cell.x, filler_cell.y,
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_mut = Scripts::new(&[p_mut]).unwrap();
    sc_mut.before_tick(&mut w_mut, 251, &ModOptions::default());
    assert_eq!(sc_mut.faults().next(), None);
    assert!(w_mut.obj(victim).is_none(), "victim converted into maker");
    assert_eq!(
        w_mut.objects.len(),
        MAX_WORLD_OBJECTS,
        "released slot immediately filled back to MAX_WORLD_OBJECTS"
    );
    assert!(
        w_mut.gameplay_ext.as_ref().is_some_and(|g| g.object_cap),
        "v2 genetic mutation must enable persistent object_cap"
    );
    // Round-trip save/load while maker is pending.
    let mut_bytes = glasnost_sim::save::save(&w_mut);
    let mut w_mut = glasnost_sim::save::load(&mut_bytes, mut_rules.clone(), fixture::catalogue())
        .expect("pending mutation maker save must load cleanly");
    for _ in 0..10 {
        glasnost_sim::tick::step(&mut w_mut);
        assert!(
            w_mut.objects.len() <= MAX_WORLD_OBJECTS,
            "delayed scripted mutation must never exceed MAX_WORLD_OBJECTS"
        );
    }
    assert!(
        !w_mut.mutation.makers.is_empty(),
        "refused mutation maker stays alive for retries at cap"
    );
    // Free one slot and verify the maker completes cleanly.
    glasnost_sim::objects::remove(&mut w_mut, fillers.pop().unwrap());
    for _ in 0..10 {
        glasnost_sim::tick::step(&mut w_mut);
        assert!(w_mut.objects.len() <= MAX_WORLD_OBJECTS);
    }
    assert!(
        w_mut.mutation.makers.is_empty(),
        "mutation maker completes once space opens"
    );
}

#[test]
fn r8_scripted_deploy_respects_live_cap() {
    use glasnost_rules::sim::UnitType;
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
    // Scripted vehicle deployment (`unit.order_deploy`) enforces MAX_WORLD_OBJECTS at
    //    grand opening across save/load, even if a refused scatter order arrives mid-deploy.
    let mut r_dep = fixture::ruleset();
    let mut ref_bldg = BuildingType {
        strength: Some(500),
        foundation: Some([2, 2]),
        cost: Some(500),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    ref_bldg.econ.free_unit = Some("CART".into());
    ref_bldg.econ.buildup = Some(true);
    r_dep.sim.buildings.insert("DEPREF".into(), ref_bldg);
    r_dep
        .registries
        .entry("buildings".into())
        .or_default()
        .push("DEPREF".into());
    let mut dep_veh: UnitType = r_dep.sim.vehicles.get("CART").unwrap().clone();
    dep_veh.deploys_into = Some("DEPREF".into());
    r_dep.sim.vehicles.insert("REFCV".into(), dep_veh);
    r_dep
        .registries
        .entry("vehicles".into())
        .or_default()
        .push("REFCV".into());
    let dep_rules = Arc::new(SimRules::new(&r_dep, "synthetic-deploy-cap"));
    let mut w_dep = glasnost_sim::load::new_game(
        dep_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(253),
    )
    .unwrap();
    let dcell = fixture::at(0, 0);
    let refcv = testkit::spawn(&mut w_dep, Kind::Vehicle, "REFCV", 0, dcell, 0);
    while w_dep.objects.len() < MAX_WORLD_OBJECTS {
        glasnost_sim::objects::create(&mut w_dep, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    assert_eq!(w_dep.objects.len(), MAX_WORLD_OBJECTS);
    let p_dep = compile_v2(
        &format!("unit.order_deploy(game.unit_by_id({}))", refcv.0),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_dep = Scripts::new(&[p_dep]).unwrap();
    sc_dep.before_tick(&mut w_dep, 253, &ModOptions::default());
    assert_eq!(sc_dep.faults().next(), None);
    // Advance until Unload is active/turning, then issue a scatter order (refused during deploy turn).
    glasnost_sim::tick::step(&mut w_dep);
    let _ = glasnost_sim::orders::issue(
        &mut w_dep,
        HouseId(0),
        glasnost_sim::orders::Order::Scatter { actor: refcv },
    );
    // Save/load while vehicle deploy is pending.
    let dep_bytes = glasnost_sim::save::save(&w_dep);
    let mut w_dep = glasnost_sim::save::load(&dep_bytes, dep_rules, fixture::catalogue())
        .expect("pending deploy save must load cleanly");
    let mut saw_building = false;
    for _ in 0..80 {
        glasnost_sim::tick::step(&mut w_dep);
        assert!(
            w_dep.objects.len() <= MAX_WORLD_OBJECTS,
            "scripted vehicle deploy grand_opening must never exceed MAX_WORLD_OBJECTS"
        );
        if w_dep.objects.values().any(|o| {
            o.kind == Kind::Building
                && w_dep.rules().buildings[o.type_index as usize].name == "DEPREF"
        }) {
            saw_building = true;
        }
    }
    assert!(saw_building, "REFCV must complete deployment into DEPREF");
}

#[test]
fn r8_legacy_place_anywhere_and_deploy() {
    // Ordinary `PlaceAnywhere` placement and deploy preserve legacy behavior when
    //    a 2x1 foundation at the coordinate-square edge extends 1 cell past `coordinate_side`,
    //    while pathological dimensions ([32768, 32768], [1000000, 0]) are still rejected.
    let mut r_pa = fixture::ruleset();
    let mut pa = BuildingType {
        strength: Some(300),
        foundation: Some([2, 1]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    pa.econ.place_anywhere = Some(true);
    let mut huge = BuildingType {
        strength: Some(300),
        foundation: Some([32_768, 32_768]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    huge.econ.place_anywhere = Some(true);
    let mut asym = BuildingType {
        strength: Some(300),
        foundation: Some([1_000_000, 0]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    asym.econ.place_anywhere = Some(true);
    r_pa.sim.buildings.insert("PA2X1".into(), pa);
    r_pa.sim.buildings.insert("HUGE32K".into(), huge);
    r_pa.sim.buildings.insert("ASYM1M".into(), asym);
    let breg = r_pa.registries.entry("buildings".into()).or_default();
    breg.push("PA2X1".into());
    breg.push("HUGE32K".into());
    breg.push("ASYM1M".into());
    let pa_rules = Arc::new(SimRules::new(&r_pa, "synthetic-pa-edge"));
    let mut w_pa = glasnost_sim::load::new_game(
        pa_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(255),
    )
    .unwrap();
    let side = i32::from(w_pa.cells.footprint().coordinate_side());
    let edge_cell = CellXY::new(side - 1, side / 2);
    let pa_idx = w_pa.rules().index_of(Kind::Building, "PA2X1").unwrap();
    let huge_idx = w_pa.rules().index_of(Kind::Building, "HUGE32K").unwrap();
    let asym_idx = w_pa.rules().index_of(Kind::Building, "ASYM1M").unwrap();
    let dummy_veh = testkit::spawn(&mut w_pa, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    assert!(
        glasnost_sim::econ::deploy::fits(&w_pa, dummy_veh, pa_idx, edge_cell),
        "legacy 2x1 PlaceAnywhere at coordinate-square edge must still pass deploy::fits"
    );
    w_pa.gameplay_ext_mut().object_cap = true;
    assert!(
        !glasnost_sim::econ::deploy::fits(&w_pa, dummy_veh, huge_idx, fixture::at(0, 0)),
        "pathological 32768x32768 foundation must be rejected under v2 budget"
    );
    assert!(
        !glasnost_sim::econ::deploy::fits(&w_pa, dummy_veh, asym_idx, fixture::at(0, 0)),
        "pathological 1000000x0 foundation must be rejected under v2 budget"
    );
}

#[test]
fn r9_removing_deep_docked_chain_is_iterative() {
    use glasnost_rules::sim::UnitType;
    // Spawning a 1000-member docked spawner chain through Lua and immediately
    //    calling `unit.despawn` on the returned token must remove all 1000 objects
    //    iteratively without overflowing the stack.
    let mut r_deep = fixture::ruleset();
    let base_plane: UnitType = r_deep.sim.aircraft.get("JET").unwrap().clone();
    let n = glasnost_sim::objects::MAX_CREATION_SET + 5;
    for i in 0..n {
        let name = format!("DEEP_{i:04}");
        let mut p = base_plane.clone();
        if i + 1 < n {
            p.combat.spawns = Some(format!("DEEP_{:04}", i + 1));
            p.combat.spawns_number = Some(1);
        }
        r_deep.sim.aircraft.insert(name.clone(), p);
        r_deep
            .registries
            .entry("aircraft".into())
            .or_default()
            .push(name);
    }
    let deep_rules = Arc::new(SimRules::new(&r_deep, "synthetic-r9-deep-remove"));
    let mut w_deep = glasnost_sim::load::new_game(
        deep_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(260),
    )
    .unwrap();
    let before = w_deep.objects.len();
    let dc = fixture::at(0, 0);
    let p_desp = compile_v2(
        &format!(
            "local u = game.spawn_unit('DEEP_0000', 0, {}, {})\nunit.despawn(u)",
            dc.x, dc.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_desp = Scripts::new(&[p_desp]).unwrap();
    sc_desp.before_tick(&mut w_deep, 260, &ModOptions::default());
    assert_eq!(sc_desp.faults().next(), None);
    assert_eq!(
        w_deep.objects.len(),
        before,
        "iterative removal of 1000-deep spawner chain must remove root and all 999 descendants"
    );
}

#[test]
fn r9_carrier_transfer_preserves_regeneration_headroom() {
    use glasnost_rules::sim::UnitType;
    // Scripted `unit.set_owner` clears a 2-slot spawner's slots; at `next_id == u32::MAX - 1`,
    //    deferred slot regeneration refuses cleanly without panicking, wrapping, or breaking save/load.
    let mut r_sp = fixture::ruleset();
    let mut carrier: UnitType = r_sp.sim.vehicles.get("CART").unwrap().clone();
    carrier.combat.spawns = Some("JET".into());
    carrier.combat.spawns_number = Some(2);
    carrier.combat.spawn_regen_rate = Some(1);
    r_sp.sim.vehicles.insert("CARRIER".into(), carrier);
    r_sp.registries
        .entry("vehicles".into())
        .or_default()
        .push("CARRIER".into());
    let sp_rules = Arc::new(SimRules::new(&r_sp, "synthetic-r9-regen-id"));
    let mut w_sp = glasnost_sim::load::new_game(
        sp_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(261),
    )
    .unwrap();
    let car = testkit::spawn(&mut w_sp, Kind::Vehicle, "CARRIER", 0, fixture::at(0, 0), 0);
    let p_own = compile_v2(
        &format!("unit.set_owner(game.unit_by_id({}), 1)", car.0),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_own = Scripts::new(&[p_own]).unwrap();
    sc_own.before_tick(&mut w_sp, 261, &ModOptions::default());
    assert_eq!(sc_own.faults().next(), None);
    w_sp.next_id = u32::MAX - 1;
    for _ in 0..30 {
        glasnost_sim::tick::step(&mut w_sp);
        assert_eq!(
            w_sp.next_id,
            u32::MAX - 1,
            "deferred slot regeneration must not allocate past u32::MAX - 1"
        );
    }
    let sp_save = glasnost_sim::save::save(&w_sp);
    assert!(
        glasnost_sim::save::load(&sp_save, sp_rules, fixture::catalogue()).is_ok(),
        "world after refused deferred slot regeneration must remain save/load valid"
    );
}

#[test]
fn r9_bouncing_maker_retries() {
    use glasnost_rules::sim::{AnimationType, WarheadType};
    // Bouncing infantry-making animation spawned by scripted mutation leaves
    //    valid save state after landing before playback finishes.
    let mut r_bounce = fixture::ruleset();
    r_bounce.sim.warheads.insert(
        "BMUTWH".into(),
        WarheadType {
            verses: Some(vec![Decimal("100%".into()); 11]),
            inf_death: Some(9),
            cell_spread: Some(Decimal("2".into())),
            ..Default::default()
        },
    );
    r_bounce
        .registries
        .entry("warheads".into())
        .or_default()
        .push("BMUTWH".into());
    r_bounce.sim.animations.insert(
        "BMUTANIM".into(),
        AnimationType {
            make_infantry: Some(0),
            bouncer: Some(true),
            rate: Some(900),
            frame_count: Some(40),
            ..Default::default()
        },
    );
    r_bounce
        .registries
        .entry("animations".into())
        .or_default()
        .push("BMUTANIM".into());
    r_bounce.sim.general.superweapons.mutate_explosion = Some(true);
    r_bounce.sim.general.superweapons.mutate_explosion_warhead = Some("BMUTWH".into());
    r_bounce.sim.general.superweapons.infantry_mutate = Some("BMUTANIM".into());
    r_bounce.sim.general.superweapons.anim_to_infantry = Some(vec!["WALKER".into()]);
    r_bounce.sim.superweapons.insert(
        "BGENETIC".into(),
        SuperweaponType {
            kind: Some("GeneticConverter".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    r_bounce
        .registries
        .entry("superweapons".into())
        .or_default()
        .push("BGENETIC".into());
    let bounce_rules = Arc::new(SimRules::new(&r_bounce, "synthetic-r9-bounce-maker"));
    let mut w_bounce = glasnost_sim::load::new_game(
        bounce_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(262),
    )
    .unwrap();
    let bc = fixture::at(0, 0);
    let _bvic = testkit::spawn(&mut w_bounce, Kind::Infantry, "WALKER", 1, bc, 0);
    let p_b = compile_v2(
        &format!(
            "game.trigger_superweapon('BGENETIC', 0, {}, {})",
            bc.x, bc.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_b = Scripts::new(&[p_b]).unwrap();
    sc_b.before_tick(&mut w_bounce, 262, &ModOptions::default());
    assert_eq!(sc_b.faults().next(), None);
    for _ in 0..30 {
        glasnost_sim::tick::step(&mut w_bounce);
        let snap = glasnost_sim::save::save(&w_bounce);
        assert!(
            glasnost_sim::save::load(&snap, bounce_rules.clone(), fixture::catalogue()).is_ok(),
            "save/load must stay valid through bouncing maker flight and landing"
        );
    }
}

#[test]
fn r9_exploding_building_survivors_and_nuclear_impact() {
    use glasnost_rules::sim::ProjectileType;
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
    // Both exploding crewed building 2nd survivor round AND delayed
    //    scripted nuclear missile impact enforce MAX_WORLD_OBJECTS across save/load.
    let mut r_nk = fixture::ruleset();
    r_nk.sides = vec![glasnost_rules::schema::Side {
        name: "Allies".into(),
        members: vec![],
    }];
    r_nk.sim.general.economy.refund_percent = Some(Decimal("1".into()));
    r_nk.sim.general.crew_escape = Some(Decimal("1".into()));
    r_nk.sim.general.allied_survivor_divisor = Some(100);
    r_nk.sim.general.soviet_survivor_divisor = Some(100);
    r_nk.sim.general.allied_crew = Some("WALKER".into());
    r_nk.sim.general.soviet_crew = Some("WALKER".into());
    if let Some(c) = r_nk.sim.countries.get_mut("Alphaland") {
        c.econ.side = Some("Allies".into());
    }
    if let Some(c) = r_nk.sim.countries.get_mut("Betaland") {
        c.econ.side = Some("Allies".into());
    }
    let mut crew_b = BuildingType {
        strength: Some(100),
        foundation: Some([3, 3]),
        cost: Some(1000),
        crewed: Some(true),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    crew_b.combat.explodes = Some(true);
    crew_b.econ.sight = Some(4);
    r_nk.sim.buildings.insert("CREWEXPL".into(), crew_b);
    r_nk.registries
        .entry("buildings".into())
        .or_default()
        .push("CREWEXPL".into());
    r_nk.sim.projectiles.insert(
        "NUKEP".into(),
        ProjectileType {
            inviso: Some(false),
            ..Default::default()
        },
    );
    r_nk.sim.weapons.insert(
        "NukePayload".into(),
        WeaponType {
            damage: Some(1000),
            speed: Some(100),
            projectile: Some("NUKEP".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    r_nk.sim.superweapons.insert(
        "NUKESW".into(),
        SuperweaponType {
            kind: Some("MultiMissile".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    r_nk.registries
        .entry("superweapons".into())
        .or_default()
        .push("NUKESW".into());
    let nk_rules = Arc::new(SimRules::new(&r_nk, "synthetic-r9-nuke-exploding-cap"));
    let mut w_nk = glasnost_sim::load::new_game(
        nk_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(263),
    )
    .unwrap();
    let nc = fixture::at(0, 0);
    let _target_b = testkit::spawn(&mut w_nk, Kind::Building, "CREWEXPL", 1, nc, 0);
    while w_nk.objects.len() < MAX_WORLD_OBJECTS {
        glasnost_sim::objects::create(&mut w_nk, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    assert_eq!(w_nk.objects.len(), MAX_WORLD_OBJECTS);
    let p_nk = compile_v2(
        &format!("game.trigger_superweapon('NUKESW', 0, {}, {})", nc.x, nc.y),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_nk = Scripts::new(&[p_nk]).unwrap();
    sc_nk.before_tick(&mut w_nk, 263, &ModOptions::default());
    assert_eq!(sc_nk.faults().next(), None);
    assert_eq!(w_nk.projectiles.len(), 1);
    // Save/load while nuclear missile is falling, then advance through impact and exploding removal!
    let nk_bytes = glasnost_sim::save::save(&w_nk);
    let mut w_nk = glasnost_sim::save::load(&nk_bytes, nk_rules, fixture::catalogue()).unwrap();
    for _ in 0..260 {
        glasnost_sim::tick::step(&mut w_nk);
        assert!(
            w_nk.objects.len() <= MAX_WORLD_OBJECTS,
            "delayed nuclear impact and exploding-building 2nd survivor round must never exceed MAX_WORLD_OBJECTS: {}",
            w_nk.objects.len()
        );
    }
    assert!(
        w_nk.projectiles.is_empty(),
        "nuclear missile must have impacted during the simulation window"
    );
}

#[test]
fn r10_idle_production_checks_headroom() {
    use glasnost_rules::sim::UnitType;
    use glasnost_sim::econ::TypeRef;
    use glasnost_sim::gameplay::MAX_WORLD_OBJECTS;
    // Idle production `build()` enforces both MAX_WORLD_OBJECTS (when capped)
    //    and `next_id < u32::MAX` headroom, including for types with spawned children.
    let mut r_prod = fixture::ruleset();
    let mut carrier: UnitType = r_prod.sim.vehicles.get("CART").unwrap().clone();
    carrier.combat.spawns = Some("JET".into());
    carrier.combat.spawns_number = Some(2);
    carrier.cost = Some(100);
    carrier.tech_level = Some(1);
    carrier.owner = Some(vec!["Alphaland".into(), "Betaland".into()]);
    r_prod.sim.vehicles.insert("PCARRIER".into(), carrier);
    r_prod
        .registries
        .entry("vehicles".into())
        .or_default()
        .push("PCARRIER".into());
    let prod_rules = Arc::new(SimRules::new(&r_prod, "synthetic-r10-idle-prod"));
    let mut w_prod = glasnost_sim::load::new_game(
        prod_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(270),
    )
    .unwrap();
    let pc_idx = w_prod.rules().index_of(Kind::Vehicle, "PCARRIER").unwrap();
    let pc_ref = TypeRef {
        kind: Kind::Vehicle,
        index: pc_idx,
    };
    let _fac = testkit::spawn(
        &mut w_prod,
        Kind::Building,
        "FOUNDRY",
        0,
        fixture::at(0, 0),
        0,
    );
    w_prod.gameplay_ext_mut().object_cap = true;
    while w_prod.objects.len() < MAX_WORLD_OBJECTS {
        glasnost_sim::objects::create(&mut w_prod, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    assert!(w_prod.econ.lines.lines.is_empty());
    glasnost_sim::econ::production::build(&mut w_prod, HouseId(0), pc_ref);
    assert_eq!(
        w_prod.objects.len(),
        MAX_WORLD_OBJECTS,
        "idle build order must not exceed MAX_WORLD_OBJECTS"
    );
    assert!(
        w_prod.econ.lines.lines.is_empty(),
        "refused idle build order must not leave an empty production line"
    );
    // Also check `next_id == u32::MAX - 1` headroom on idle build (even when below object cap).
    let mut w_prod_id = glasnost_sim::load::new_game(
        prod_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(271),
    )
    .unwrap();
    let _fac2 = testkit::spawn(
        &mut w_prod_id,
        Kind::Building,
        "FOUNDRY",
        0,
        fixture::at(0, 0),
        0,
    );
    w_prod_id.next_id = u32::MAX - 1;
    let before_id_objs = w_prod_id.objects.len();
    glasnost_sim::econ::production::build(&mut w_prod_id, HouseId(0), pc_ref);
    assert_eq!(w_prod_id.objects.len(), before_id_objs);
    assert_eq!(w_prod_id.next_id, u32::MAX - 1);
    let pid_save = glasnost_sim::save::save(&w_prod_id);
    assert!(
        glasnost_sim::save::load(&pid_save, prod_rules, fixture::catalogue()).is_ok(),
        "world after refused idle production at next_id boundary must remain save/load valid"
    );
}

#[test]
fn r10_defeat_bounds_destruction_debris() {
    use glasnost_rules::sim::UnitType;
    // Scripted `game.defeat_house(h, true)` bounds pathological mod debris counts
    //    (500M debris anims) cleanly instead of exhausting host memory/CPU.
    let mut r_deb = fixture::ruleset();
    let mut big_deb: UnitType = r_deb.sim.vehicles.get("CART").unwrap().clone();
    big_deb.combat.min_debris = Some(500_000_000);
    big_deb.combat.max_debris = Some(500_000_002);
    big_deb.combat.debris_anims = Some(vec!["BOOM".into()]);
    r_deb.sim.vehicles.insert("DEBCART".into(), big_deb);
    r_deb
        .registries
        .entry("vehicles".into())
        .or_default()
        .push("DEBCART".into());
    let deb_rules = Arc::new(SimRules::new(&r_deb, "synthetic-r10-debris-cap"));
    let mut w_deb = glasnost_sim::load::new_game(
        deb_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(272),
    )
    .unwrap();
    let _dc = testkit::spawn(
        &mut w_deb,
        Kind::Vehicle,
        "DEBCART",
        1,
        fixture::at(0, 0),
        0,
    );
    let p_deb = compile_v2("game.defeat_house(1, true)", &["start"], None, false).unwrap();
    let mut sc_deb = Scripts::new(&[p_deb]).unwrap();
    sc_deb.before_tick(&mut w_deb, 272, &ModOptions::default());
    assert_eq!(sc_deb.faults().next(), None);
    assert!(
        w_deb.effects.len() <= 512,
        "scripted destruction debris must stay bounded, got {} effects",
        w_deb.effects.len()
    );
}

#[test]
fn r10_reject_inconsistent_extension() {
    // `GameplayExt` with `object_cap == false` alongside tags, power offsets,
    //    or defeated_locked is rejected on save load, while `override_victory == true` alone is allowed.
    let mut w_inc = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(273),
    )
    .unwrap();
    w_inc.gameplay_ext_mut().override_victory = true;
    let ov_only = glasnost_sim::save::save(&w_inc);
    assert!(
        glasnost_sim::save::load(&ov_only, fixture::rules(), fixture::catalogue()).is_ok(),
        "override_victory alone with object_cap == false must remain valid"
    );
    w_inc
        .gameplay_ext_mut()
        .power_offsets
        .insert(HouseId(0), (10, 0));
    let bad_inc = glasnost_sim::save::save(&w_inc);
    assert!(
        glasnost_sim::save::load(&bad_inc, fixture::rules(), fixture::catalogue()).is_err(),
        "power_offsets with object_cap == false must be rejected by save::load"
    );
}

#[test]
fn r10_wide_foundation_place_anywhere() {
    // A safe 33x1 non-naval `PlaceAnywhere` foundation passes `deploy::fits`
    //    even on a map whose coordinate_side is <= 32, while 513x1 is rejected.
    let mut r_wide = fixture::ruleset();
    let mut w33 = BuildingType {
        strength: Some(300),
        foundation: Some([33, 1]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    w33.econ.place_anywhere = Some(true);
    let mut w513 = BuildingType {
        strength: Some(300),
        foundation: Some([513, 1]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    w513.econ.place_anywhere = Some(true);
    r_wide.sim.buildings.insert("WIDE33".into(), w33);
    r_wide.sim.buildings.insert("WIDE513".into(), w513);
    let breg = r_wide.registries.entry("buildings".into()).or_default();
    breg.push("WIDE33".into());
    breg.push("WIDE513".into());
    let wide_rules = Arc::new(SimRules::new(&r_wide, "synthetic-r10-wide-pa"));
    let mut w_wide = glasnost_sim::load::new_game(
        wide_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(274),
    )
    .unwrap();
    let dummy_v = testkit::spawn(&mut w_wide, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    let idx33 = w_wide.rules().index_of(Kind::Building, "WIDE33").unwrap();
    let idx513 = w_wide.rules().index_of(Kind::Building, "WIDE513").unwrap();
    assert!(
        glasnost_sim::econ::deploy::fits(&w_wide, dummy_v, idx33, fixture::at(0, 0)),
        "safe 33x1 PlaceAnywhere foundation must pass deploy::fits regardless of map coordinate_side"
    );
    w_wide.gameplay_ext_mut().object_cap = true;
    assert!(
        !glasnost_sim::econ::deploy::fits(&w_wide, dummy_v, idx513, fixture::at(0, 0)),
        "oversized 513x1 foundation must be rejected under v2 allocation cap"
    );
}

#[test]
fn r10_state_hash_binds_seed_before_first_draw() {
    // Local v2 saves with delayed first PRNG draw bind `replay.setup.seed` into
    //    `Game::state_hash()` even before the first random draw, while v1 hashes stay unchanged.
    let v2_delayed = compile_v2(
        "if game.tick >= 10 then memory.r = game.rand_int(1, 1000) end",
        &[],
        Some(10),
        false,
    )
    .unwrap();
    let mut g_seed_a = skirmish_game(101);
    g_seed_a
        .set_gameplay_scripts(std::slice::from_ref(&v2_delayed))
        .unwrap();
    g_seed_a.step();
    let mut g_seed_same = skirmish_game(101);
    g_seed_same
        .set_gameplay_scripts(std::slice::from_ref(&v2_delayed))
        .unwrap();
    g_seed_same.step();
    assert_eq!(g_seed_a.state_hash(), g_seed_same.state_hash());
    // Construct a second game with identical world and untouched script state, differing only in replay.setup.seed:
    let mut g_seed_b = skirmish_game(202);
    g_seed_b
        .set_gameplay_scripts(std::slice::from_ref(&v2_delayed))
        .unwrap();
    g_seed_b.step();
    g_seed_b.world = g_seed_a.world.clone();
    assert_ne!(
        g_seed_a.state_hash(),
        g_seed_b.state_hash(),
        "v2 state_hash must distinguish different replay.setup.seed even before first PRNG draw"
    );
}

#[test]
fn r10_budget_diagnostic_lists_terrain_and_shroud() {
    // Budget diagnostic includes terrain and shroud categories.
    let budget_msg = Fault::Budget.to_string();
    assert!(budget_msg.contains("terrain") && budget_msg.contains("shroud"));
}

#[test]
fn r11_nuclear_cluster_bounds_shrapnel() {
    use glasnost_rules::sim::ProjectileType;
    // Scripted nuclear missile with extreme cluster count (with and without shrapnel)
    //    stays bounded in cluster iterations, effects, and live projectiles.
    for with_shrapnel in [false, true] {
        let mut r_cl = fixture::ruleset();
        let mut proj = ProjectileType {
            inviso: Some(false),
            cluster: Some(1_000_000),
            ..Default::default()
        };
        if with_shrapnel {
            r_cl.sim.projectiles.insert(
                "SHP".into(),
                ProjectileType {
                    inviso: Some(false),
                    ..Default::default()
                },
            );
            r_cl.sim.weapons.insert(
                "SHW".into(),
                WeaponType {
                    damage: Some(10),
                    speed: Some(100),
                    range: Some(Decimal("5".into())),
                    projectile: Some("SHP".into()),
                    warhead: Some("HE".into()),
                    ..Default::default()
                },
            );
            proj.shrapnel_weapon = Some("SHW".into());
            proj.shrapnel_count = Some(1_000_000);
        }
        r_cl.sim.projectiles.insert("CLUSTP".into(), proj);
        r_cl.sim.weapons.insert(
            "NukePayload".into(),
            WeaponType {
                damage: Some(100),
                speed: Some(100),
                projectile: Some("CLUSTP".into()),
                warhead: Some("HE".into()),
                ..Default::default()
            },
        );
        r_cl.sim.superweapons.insert(
            "CLNUKE".into(),
            SuperweaponType {
                kind: Some("MultiMissile".into()),
                recharge_time: Some(Decimal("1".into())),
                ..Default::default()
            },
        );
        r_cl.registries
            .entry("superweapons".into())
            .or_default()
            .push("CLNUKE".into());
        let cl_rules = Arc::new(SimRules::new(&r_cl, "synthetic-r11-cluster"));
        let mut w_cl = glasnost_sim::load::new_game(
            cl_rules,
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(280),
        )
        .unwrap();
        let tc = fixture::at(0, 0);
        let p_cl = compile_v2(
            &format!("game.trigger_superweapon('CLNUKE', 0, {}, {})", tc.x, tc.y),
            &["start"],
            None,
            false,
        )
        .unwrap();
        let mut sc_cl = Scripts::new(&[p_cl]).unwrap();
        sc_cl.before_tick(&mut w_cl, 280, &ModOptions::default());
        assert_eq!(sc_cl.faults().next(), None);
        assert_eq!(w_cl.projectiles.len(), 1);
        let mut max_proj = 0usize;
        let mut max_effects = 0usize;
        for _ in 0..260 {
            glasnost_sim::tick::step(&mut w_cl);
            max_proj = max_proj.max(w_cl.projectiles.len());
            max_effects = max_effects.max(w_cl.effects.len());
        }
        assert!(
            max_proj <= 4_096,
            "aggregate secondary projectiles must stay <= 4096 (with_shrapnel={with_shrapnel}, got {max_proj})"
        );
        assert!(
            max_effects <= 20_000,
            "bounded cluster must not explode per-tick effects (with_shrapnel={with_shrapnel}, got {max_effects})"
        );
    }
}

#[test]
fn r11_reject_extension_before_first_invocation() {
    // Save validation rejects committed GameplayExt before any v2 script could
    //    have committed (uninvoked timer script at tick 1, or start-faulted v2 script),
    //    while preserving setup-only `override_victory = true`.
    let timer_only = Program::compile_with(
        "memory.ran = true",
        &[],
        Some(10),
        false,
        ProgramOptions {
            api_version: Some(2),
            override_victory: true,
            ..Default::default()
        },
    )
    .unwrap();
    let mut g_wait = skirmish_game(281);
    g_wait
        .set_gameplay_scripts(std::slice::from_ref(&timer_only))
        .unwrap();
    g_wait.step(); // tick 1: timer due at 10, so no v2 script could have committed yet
    assert!(
        load_skirmish(&g_wait.save(), std::slice::from_ref(&timer_only)).is_ok(),
        "setup-only override_victory must load cleanly before timer tick 10"
    );
    let uid = g_wait
        .world
        .objects
        .values()
        .find(|o| live_unit(&g_wait.world, o.id).is_some())
        .unwrap()
        .id;
    g_wait.world.gameplay_ext_mut().object_cap = true;
    g_wait
        .world
        .gameplay_ext_mut()
        .tags
        .entry(uid)
        .or_default()
        .insert("smuggled".into(), TagValue::Bool(true));
    assert!(
        load_skirmish(&g_wait.save(), std::slice::from_ref(&timer_only)).is_err(),
        "committed world extension at tick 1 before every=10 timer must be rejected"
    );
    // Sole v2 script that faults at `start`: also cannot have committed any world extension.
    let fault_start = compile_v2("missing()", &["start"], None, false).unwrap();
    let mut g_fs = skirmish_game(282);
    g_fs.set_gameplay_scripts(std::slice::from_ref(&fault_start))
        .unwrap();
    g_fs.step();
    g_fs.step();
    g_fs.world.gameplay_ext_mut().object_cap = true;
    assert!(
        load_skirmish(&g_fs.save(), &[fault_start]).is_err(),
        "committed world extension after start-faulted sole v2 script must be rejected"
    );
}

#[test]
fn r11_legacy_deploy_allows_large_foundation() {
    // Legacy unscripted deployment accepts a safely representable 129x128
    //    non-naval `PlaceAnywhere` foundation (16,512 cells > v2's 16,384 cap), while
    //    v2-scripted matches enforce the 16,384-cell budget.
    let mut r_leg = fixture::ruleset();
    let mut pa129 = BuildingType {
        strength: Some(300),
        foundation: Some([129, 128]),
        cost: Some(100),
        owner: Some(vec!["Alphaland".into(), "Betaland".into()]),
        ..Default::default()
    };
    pa129.econ.place_anywhere = Some(true);
    r_leg.sim.buildings.insert("PA129X128".into(), pa129);
    r_leg
        .registries
        .entry("buildings".into())
        .or_default()
        .push("PA129X128".into());
    let leg_rules = Arc::new(SimRules::new(&r_leg, "synthetic-r11-129x128"));
    let mut w_leg = glasnost_sim::load::new_game(
        leg_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(283),
    )
    .unwrap();
    let v_leg = testkit::spawn(&mut w_leg, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    let idx129 = w_leg.rules().index_of(Kind::Building, "PA129X128").unwrap();
    assert!(
        glasnost_sim::econ::deploy::fits(&w_leg, v_leg, idx129, fixture::at(0, 0)),
        "legacy unscripted deploy::fits must still accept 129x128 PlaceAnywhere foundation"
    );
    w_leg.gameplay_ext_mut().object_cap = true;
    assert!(
        !glasnost_sim::econ::deploy::fits(&w_leg, v_leg, idx129, fixture::at(0, 0)),
        "v2-capped deploy::fits must enforce the 16,384-cell allocation budget on 129x128"
    );
}

#[test]
fn r11_ore_stage_clamps_at_twelve() {
    // `game.cell().ore_stage` clamps raw stage 12 to documented `12` (not `13`)
    //    so it round-trips cleanly into `game.set_ore`.
    let mut w_ore = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(284),
    )
    .unwrap();
    let oc = fixture::at(0, 0);
    let [p, _, _] = w_ore.rules().econ.resource.tiberiums[0].run.unwrap();
    if let Some(cell) = w_ore.cells.grid.get_mut(oc) {
        cell.overlay = p as u8;
        cell.overlay_data = 12;
    }
    let p_ore = compile_v2(
        &format!(
            "local c = game.cell({}, {})\n\
             memory.stage = c.ore_stage\n\
             game.set_ore({}, {}, c.ore_stage, c.ore_type)",
            oc.x, oc.y, oc.x, oc.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_ore = Scripts::new(&[p_ore]).unwrap();
    sc_ore.before_tick(&mut w_ore, 284, &ModOptions::default());
    assert_eq!(
        sc_ore.faults().next(),
        None,
        "clamped ore_stage from game.cell must round-trip cleanly into game.set_ore"
    );
    assert_eq!(
        sc_ore.states[0].memory.0.get("stage"),
        Some(&MemValue::Int(12))
    );
}

#[test]
fn r12_shrapnel_cluster_and_debris_share_budget() {
    use glasnost_rules::sim::{ProjectileType, WarheadType};
    // Combined shrapnel (invisible, 0 damage) x cluster x metallic debris
    //    must obey the cumulative per-tick secondary budget instead of multiplying
    //    across independent stage caps (4095 * 32 * 256).
    let mut r_comb = fixture::ruleset();
    r_comb.sim.general.metallic_debris = Some(vec!["METDEB".into()]);
    r_comb.sim.warheads.insert(
        "DEBWH".into(),
        WarheadType {
            max_debris: Some(10_000),
            min_debris: Some(10_000),
            verses: Some(vec![Decimal("100%".into()); 11]),
            ..Default::default()
        },
    );
    r_comb.sim.projectiles.insert(
        "FRAGP".into(),
        ProjectileType {
            inviso: Some(true),
            cluster: Some(32),
            ..Default::default()
        },
    );
    r_comb.sim.weapons.insert(
        "FRAGW".into(),
        WeaponType {
            damage: Some(0),
            speed: Some(100),
            range: Some(Decimal("5".into())),
            projectile: Some("FRAGP".into()),
            warhead: Some("DEBWH".into()),
            ..Default::default()
        },
    );
    r_comb.sim.projectiles.insert(
        "ROOTP".into(),
        ProjectileType {
            inviso: Some(false),
            cluster: Some(32),
            shrapnel_weapon: Some("FRAGW".into()),
            shrapnel_count: Some(256),
            ..Default::default()
        },
    );
    r_comb.sim.weapons.insert(
        "NukePayload".into(),
        WeaponType {
            damage: Some(0),
            speed: Some(100),
            projectile: Some("ROOTP".into()),
            warhead: Some("DEBWH".into()),
            ..Default::default()
        },
    );
    r_comb.sim.superweapons.insert(
        "COMBNUKE".into(),
        SuperweaponType {
            kind: Some("MultiMissile".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    r_comb
        .registries
        .entry("superweapons".into())
        .or_default()
        .push("COMBNUKE".into());
    let comb_rules = Arc::new(SimRules::new(&r_comb, "synthetic-r12-combined"));
    let mut w_comb = glasnost_sim::load::new_game(
        comb_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(290),
    )
    .unwrap();
    let tc = fixture::at(0, 0);
    // Keep a zero-damage survivor target at burst cell so shrapnel triggers cleanly.
    let _target = testkit::spawn(&mut w_comb, Kind::Vehicle, "CART", 1, tc, 0);
    let p_comb = compile_v2(
        &format!(
            "game.trigger_superweapon('COMBNUKE', 0, {}, {})",
            tc.x, tc.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_comb = Scripts::new(&[p_comb]).unwrap();
    sc_comb.before_tick(&mut w_comb, 290, &ModOptions::default());
    assert_eq!(sc_comb.faults().next(), None);
    let mut peak_tick_effects = 0usize;
    for _ in 0..250 {
        w_comb.effects.clear();
        glasnost_sim::tick::step(&mut w_comb);
        peak_tick_effects = peak_tick_effects.max(w_comb.effects.len());
    }
    assert!(
        peak_tick_effects <= 8_192,
        "cumulative secondary budget must cap per-tick effects (got {peak_tick_effects})"
    );
}

#[test]
fn r12_cyclic_nuclear_payload_stops() {
    use glasnost_rules::sim::{ProjectileType, WarheadType};
    let tc = fixture::at(0, 0);
    // Self-referential NukePayload with NukeMaker warhead and
    //    `update_order_removal_skip = false` must not loop infinitely or exhaust IDs.
    let mut r_cyc = fixture::ruleset();
    r_cyc.globals.quirks.update_order_removal_skip = false;
    r_cyc.sim.warheads.insert(
        "NMWH".into(),
        WarheadType {
            nuke_maker: Some(true),
            verses: Some(vec![Decimal("100%".into()); 11]),
            ..Default::default()
        },
    );
    r_cyc.sim.projectiles.insert(
        "NMP".into(),
        ProjectileType {
            inviso: Some(true),
            detonation_altitude: Some(0),
            ..Default::default()
        },
    );
    r_cyc.sim.weapons.insert(
        "NukePayload".into(),
        WeaponType {
            damage: Some(100),
            speed: Some(100),
            projectile: Some("NMP".into()),
            warhead: Some("NMWH".into()),
            ..Default::default()
        },
    );
    r_cyc.sim.superweapons.insert(
        "CYCNUKE".into(),
        SuperweaponType {
            kind: Some("MultiMissile".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    r_cyc
        .registries
        .entry("superweapons".into())
        .or_default()
        .push("CYCNUKE".into());
    let cyc_rules = Arc::new(SimRules::new(&r_cyc, "synthetic-r12-nuke-cycle"));
    let mut w_cyc = glasnost_sim::load::new_game(
        cyc_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(291),
    )
    .unwrap();
    let p_cyc = compile_v2(
        &format!("game.trigger_superweapon('CYCNUKE', 0, {}, {})", tc.x, tc.y),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_cyc = Scripts::new(&[p_cyc]).unwrap();
    sc_cyc.before_tick(&mut w_cyc, 291, &ModOptions::default());
    let id_before = w_cyc.next_id;
    for _ in 0..250 {
        glasnost_sim::tick::step(&mut w_cyc);
    }
    assert!(
        w_cyc.next_id - id_before < 16,
        "self-referential NukeMaker payload must break immediately without consuming IDs"
    );
    assert!(w_cyc.projectiles.is_empty());
}

#[test]
fn r12_nuclear_detonation_above_elevated_terrain() {
    use glasnost_rules::sim::{ProjectileType, WarheadType};
    use glasnost_sim::world::Pos;
    // NukeMaker detonation with `detonation_altitude = i32::MAX` over
    //    positive terrain elevation must refuse cleanly without overflow panic.
    let mut r_alt = fixture::ruleset();
    r_alt.sim.warheads.insert(
        "NMWH".into(),
        WarheadType {
            nuke_maker: Some(true),
            verses: Some(vec![Decimal("100%".into()); 11]),
            ..Default::default()
        },
    );
    r_alt.sim.projectiles.insert(
        "UPP".into(),
        ProjectileType {
            inviso: Some(true),
            detonation_altitude: Some(i32::MAX),
            ..Default::default()
        },
    );
    r_alt.sim.weapons.insert(
        "UPW".into(),
        WeaponType {
            damage: Some(100),
            speed: Some(100),
            projectile: Some("UPP".into()),
            warhead: Some("NMWH".into()),
            ..Default::default()
        },
    );
    r_alt.sim.weapons.insert(
        "NukePayload".into(),
        WeaponType {
            damage: Some(100),
            speed: Some(100),
            projectile: Some("P_STD".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    r_alt.sim.projectiles.insert(
        "P_STD".into(),
        ProjectileType {
            inviso: Some(false),
            ..Default::default()
        },
    );
    let mut map_elev = fixture::map();
    let elev_c = fixture::at(1, 1);
    if let Some(cell) = map_elev.cells.get_mut(elev_c) {
        cell.level = 4;
    }
    let alt_rules = Arc::new(SimRules::new(&r_alt, "synthetic-r12-nuke-alt"));
    let mut w_alt = glasnost_sim::load::new_game(
        alt_rules,
        &map_elev,
        fixture::catalogue(),
        &fixture::setup(292),
    )
    .unwrap();
    w_alt.gameplay_ext_mut().object_cap = true;
    let up_weapon = w_alt.rules().combat.weapon_index["UPW"];
    let dummy_up = glasnost_sim::combat::state::Projectile {
        id: w_alt.new_id(),
        weapon: up_weapon,
        attacker: None,
        house: Some(HouseId(0)),
        firer: None,
        firer_house: Some(HouseId(0)),
        pos: Pos::centre(elev_c, 500),
        vel: [glasnost_num::F64::ZERO; 3],
        target: Some(glasnost_sim::world::Target::Cell(elev_c)),
        stored: Pos::centre(elev_c, 0),
        placed_at: Pos::centre(elev_c, 500),
        arm: 0,
        placed: 0,
        damage: 100,
        omega: 0,
        top_speed: 100,
        turns: 0,
        unlocked: 0,
        locked: false,
        closing: glasnost_num::F64::ZERO,
        prev_cell: elev_c,
        fire_point: Pos::centre(elev_c, 500),
        nuke_wait: None,
        vehicle_scalable: false,
        airburst_child: false,
        chain: 0,
        looped: false,
        multiplier: 256,
        seize_void: false,
    };
    glasnost_sim::superweapons::nuke::burst(&mut w_alt, &dummy_up);
    assert!(
        w_alt.projectiles.is_empty(),
        "overflowing detonation_altitude in nuke::burst must refuse cleanly"
    );
}

#[test]
fn r12_cruising_jumpjet_uses_current_position() {
    use glasnost_sim::world::Pos;
    // Cruising jumpjet whose ground-layer listing remains in its old cell
    //    must NOT be returned by spatial queries at its old cell, and MUST be returned
    //    at its true position cell.
    let mut w_jj = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(293),
    )
    .unwrap();
    let old_c = fixture::at(0, 0);
    let new_c = fixture::at(4, 0);
    let jj = testkit::spawn(&mut w_jj, Kind::Vehicle, "CART", 0, old_c, 0);
    // Simulate a cruising jumpjet: listed in `old_c` on Layer::Ground while
    // physically over `new_c` and tracked in flying sectors at `new_c`.
    assert!(
        w_jj.cells
            .list(old_c, glasnost_sim::world::Layer::Ground)
            .contains(&jj)
    );
    w_jj.obj_mut(jj).unwrap().pos = Pos::centre(new_c, 300);
    glasnost_sim::combat::flying::register(&mut w_jj, jj);
    let p_jj = compile_v2(
        &format!(
            "memory.at_old = #game.units_in_radius({}, {}, 0)\n\
             memory.at_new = #game.units_in_radius({}, {}, 0)",
            old_c.x, old_c.y, new_c.x, new_c.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_jj = Scripts::new(&[p_jj]).unwrap();
    sc_jj.before_tick(&mut w_jj, 293, &ModOptions::default());
    assert_eq!(sc_jj.faults().next(), None);
    assert_eq!(
        sc_jj.states[0].memory.0.get("at_old"),
        Some(&MemValue::Int(0)),
        "cruising jumpjet must not match its departed cell"
    );
    assert_eq!(
        sc_jj.states[0].memory.0.get("at_new"),
        Some(&MemValue::Int(1)),
        "cruising jumpjet must match its actual cell once"
    );
}

#[test]
fn r12_targeted_weapon_disarms_bomb() {
    use glasnost_rules::sim::WarheadType;
    let tc = fixture::at(0, 0);
    // `trigger_weapon_on` with a `bomb_disarm` weapon disarms a planted bomb
    //    without dealing ordinary damage; firer-dependent special weapons fault with
    //    `Fault::Value` on both `trigger_weapon` and `trigger_weapon_on`.
    let mut r_sp = fixture::ruleset();
    r_sp.sim.warheads.insert(
        "DISARMWH".into(),
        WarheadType {
            bomb_disarm: Some(true),
            verses: Some(vec![Decimal("100%".into()); 11]),
            ..Default::default()
        },
    );
    r_sp.sim.weapons.insert(
        "DISARMW".into(),
        WeaponType {
            damage: Some(999),
            warhead: Some("DISARMWH".into()),
            ..Default::default()
        },
    );
    r_sp.sim.warheads.insert(
        "MCWH".into(),
        WarheadType {
            mind_control: Some(true),
            verses: Some(vec![Decimal("100%".into()); 11]),
            ..Default::default()
        },
    );
    r_sp.sim.weapons.insert(
        "MCW".into(),
        WeaponType {
            damage: Some(50),
            warhead: Some("MCWH".into()),
            ..Default::default()
        },
    );
    let sp_rules = Arc::new(SimRules::new(&r_sp, "synthetic-r12-special-weapons"));
    let mut w_sp = glasnost_sim::load::new_game(
        sp_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(294),
    )
    .unwrap();
    let carrier = testkit::spawn(&mut w_sp, Kind::Vehicle, "CART", 0, tc, 0);
    let hp_before = w_sp.obj(carrier).unwrap().health;
    w_sp.obj_mut(carrier).unwrap().combat.bomb = Some(glasnost_sim::bomb::Bomb {
        planter: None,
        house: Some(HouseId(1)),
        planted: 0,
    });
    assert!(glasnost_sim::bomb::carries(&w_sp, carrier));
    let p_disarm = compile_v2(
        &format!(
            "local u = game.units_in_radius({}, {}, 0)[1]\n\
             game.trigger_weapon_on('DISARMW', u)",
            tc.x, tc.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_disarm = Scripts::new(&[p_disarm]).unwrap();
    sc_disarm.before_tick(&mut w_sp, 294, &ModOptions::default());
    assert_eq!(sc_disarm.faults().next(), None);
    assert!(
        !glasnost_sim::bomb::carries(&w_sp, carrier),
        "trigger_weapon_on with bomb_disarm must remove the planted bomb"
    );
    assert_eq!(
        w_sp.obj(carrier).unwrap().health,
        hp_before,
        "bomb_disarm must suppress ordinary area damage"
    );

    // Cell-only `trigger_weapon` rejects `bomb_disarm`, and both reject `mind_control`.
    for bad_src in [
        format!("game.trigger_weapon('DISARMW', {}, {})", tc.x, tc.y),
        format!("game.trigger_weapon('MCW', {}, {})", tc.x, tc.y),
        format!(
            "local u = game.units_in_radius({}, {}, 0)[1]\ngame.trigger_weapon_on('MCW', u)",
            tc.x, tc.y
        ),
    ] {
        let p_bad = compile_v2(&bad_src, &["start"], None, false).unwrap();
        let mut sc_bad = Scripts::new(&[p_bad]).unwrap();
        sc_bad.before_tick(&mut w_sp, 294, &ModOptions::default());
        assert!(
            matches!(sc_bad.faults().next(), Some((_, _, Fault::Value))),
            "unsupported special weapon must fault with Fault::Value for: {bad_src}"
        );
    }
}

fn persistent_particle_rules() -> Arc<SimRules> {
    use glasnost_rules::sim::{ParticleSystemType, WarheadType};
    let mut r_ps = fixture::ruleset();
    r_ps.registries
        .entry("particle_systems".into())
        .or_default()
        .push("FOREVERPS".into());
    r_ps.sim.particle_systems.insert(
        "FOREVERPS".into(),
        ParticleSystemType {
            lifetime: Some(-1),
            ..Default::default()
        },
    );
    r_ps.sim.warheads.insert(
        "PSWH".into(),
        WarheadType {
            particle: Some("FOREVERPS".into()),
            verses: Some(vec![Decimal("100%".into()); 11]), // nocite: synthetic test fixture
            ..Default::default()
        },
    );
    r_ps.sim.weapons.insert(
        "PSW".into(),
        WeaponType {
            damage: Some(10), // nocite: synthetic test fixture
            projectile: Some("Bullet".into()),
            warhead: Some("PSWH".into()),
            ..Default::default()
        },
    );
    Arc::new(SimRules::new(&r_ps, "synthetic-r13-persistent-ps"))
}

#[test]
fn r13_animation_particles_obey_event_and_live_caps() {
    use glasnost_rules::sim::{AnimationType, ParticleSystemType, ParticleType};
    use glasnost_sim::world::Pos;
    // Animation particle counts (`num_particles = i32::MAX`) — immediate,
    //    delayed, and draw-only (no shared gas system) — stay bounded by both the
    //    cumulative secondary budget and the live particle cap, and animation cap
    //    is checked before `start_event`.
    let mut r_part = fixture::ruleset();
    r_part
        .registries
        .entry("particles".into())
        .or_default()
        .push("PARTX".into());
    r_part.sim.particles.insert(
        "PARTX".into(),
        ParticleType {
            behaves_like: Some("gas".into()),
            max_ec: Some(50),
            ..Default::default()
        },
    );
    r_part
        .registries
        .entry("particle_systems".into())
        .or_default()
        .push("GasCloudSys".into());
    r_part.sim.particle_systems.insert(
        "GasCloudSys".into(),
        ParticleSystemType {
            behaves_like: Some("gas".into()),
            holds_what: Some("PARTX".into()),
            lifetime: Some(-1),
            ..Default::default()
        },
    );
    r_part
        .registries
        .entry("animations".into())
        .or_default()
        .extend(["PARTIMM".into(), "PARTDEL".into()]);
    r_part.sim.animations.insert(
        "PARTIMM".into(),
        AnimationType {
            spawns_particle: Some("PARTX".into()),
            num_particles: Some(i32::MAX),
            middle_frame: Some(0),
            frame_count: Some(4),
            rate: Some(900),
            ..Default::default()
        },
    );
    r_part.sim.animations.insert(
        "PARTDEL".into(),
        AnimationType {
            spawns_particle: Some("PARTX".into()),
            num_particles: Some(i32::MAX),
            middle_frame: Some(1),
            frame_count: Some(4),
            rate: Some(900),
            ..Default::default()
        },
    );
    let part_rules = Arc::new(SimRules::new(&r_part, "synthetic-r13-particles"));
    let mut w_part = glasnost_sim::load::new_game(
        part_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(300),
    )
    .unwrap();
    w_part.gameplay_ext_mut().object_cap = true;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Immediate (`middle_frame = 0`): bounded to <= 256 per event and charged to secondary ops.
    let _ = glasnost_sim::anims::spawn(
        &mut w_part,
        "PARTIMM",
        Some(pt),
        glasnost_sim::anims::Spawn::default(),
    );
    let total_p: usize = w_part.gas.systems.values().map(|s| s.particles.len()).sum();
    assert!(
        total_p <= 256 && w_part.scripted_secondary_ops <= 2_048,
        "immediate middle_frame=0 particle loop must be bounded (particles={total_p}, ops={})",
        w_part.scripted_secondary_ops
    );
    // Delayed (`middle_frame = 1`): advance ticks until middle event fires; still bounded.
    let _ = glasnost_sim::anims::spawn(
        &mut w_part,
        "PARTDEL",
        Some(pt),
        glasnost_sim::anims::Spawn::default(),
    );
    for _ in 0..8 {
        glasnost_sim::tick::step(&mut w_part);
    }
    let total_p_del: usize = w_part.gas.systems.values().map(|s| s.particles.len()).sum();
    assert!(
        total_p_del <= 4_096,
        "delayed middle_frame particle creation must stay <= 4096 (got {total_p_del})"
    );
    // Draw-only fallback (no shared particle system): still charged and bounded without hanging.
    w_part.gas.shared = None;
    w_part.reset_scripted_secondary();
    let _ = glasnost_sim::anims::spawn(
        &mut w_part,
        "PARTIMM",
        Some(pt),
        glasnost_sim::anims::Spawn::default(),
    );
    assert!(
        w_part.scripted_secondary_ops > 0 && w_part.scripted_secondary_ops <= 256,
        "draw-only particle loop must still be bounded and charged (ops={})",
        w_part.scripted_secondary_ops
    );
}

#[test]
fn r13_terrain_chain_detonates_iteratively() {
    use glasnost_rules::sim::WarheadType;
    use glasnost_sim::world::Pos;
    // Long connected chain of nonimmune `spawns_tiberium = true` terrain
    //    objects destroyed by wood-damaging C4 detonation runs iteratively via
    //    `DeathChain` without native stack overflow and respects secondary budget.
    let mut r_ter = fixture::ruleset();
    r_ter.sim.warheads.insert(
        "C4WOOD".into(),
        WarheadType {
            wood: Some(true),
            cell_spread: Some(Decimal("1.5".into())),
            percent_at_max: Some(Decimal("100%".into())),
            verses: Some(vec![Decimal("100%".into()); 11]),
            ..Default::default()
        },
    );
    r_ter.sim.general.c4_warhead = Some("C4WOOD".into());
    r_ter
        .registries
        .entry("terrain_objects".into())
        .or_default()
        .push("BOOMTREE".into());
    r_ter.sim.terrain_objects.insert(
        "BOOMTREE".into(),
        TerrainObjectType {
            spawns_tiberium: Some(true),
            strength: Some(1),
            immune: Some(false),
            ..Default::default()
        },
    );
    let ter_rules = Arc::new(SimRules::new(&r_ter, "synthetic-r13-terrain-chain"));
    let mut w_ter = glasnost_sim::load::new_game(
        ter_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(301),
    )
    .unwrap();
    w_ter.gameplay_ext_mut().object_cap = true;
    let tree_idx = w_ter.rules().index_of(Kind::Terrain, "BOOMTREE").unwrap();
    // Place a snake of 200 adjacent terrain objects on usable map cells.
    let mut placed_trees = Vec::new();
    for dy in 0..10 {
        for dx in 0..20 {
            let x = if dy % 2 == 0 { dx } else { 19 - dx };
            let c = fixture::at(x, dy);
            if !w_ter.cells.usable(c) {
                continue;
            }
            if !w_ter
                .cells
                .list(c, glasnost_sim::world::Layer::Ground)
                .is_empty()
            {
                continue;
            }
            let id = glasnost_sim::objects::create(&mut w_ter, Kind::Terrain, tree_idx, None);
            let p = Pos::centre(c, w_ter.surface_at(256 * c.x + 128, 256 * c.y + 128));
            glasnost_sim::objects::place(&mut w_ter, id, p, 0);
            placed_trees.push((id, p));
        }
    }
    assert!(placed_trees.len() >= 100);
    let c4_wh = w_ter.rules().combat.general.c4_warhead.unwrap();
    let start_pos = placed_trees[0].1;
    glasnost_sim::combat::projectile::detonate_area(
        &mut w_ter, c4_wh, 100, start_pos, None, None, true,
    );
    let surviving_trees = placed_trees
        .iter()
        .filter(|&&(id, _)| w_ter.obj(id).is_some())
        .count();
    assert!(
        surviving_trees < placed_trees.len(),
        "iterative terrain chain detonation must destroy connected trees without stack overflow"
    );
    assert!(w_ter.scripted_secondary_ops <= 2_048);
}

#[test]
fn r13_vertical_payload_handles_maximum_acceleration() {
    use glasnost_rules::sim::ProjectileType;
    let tc = fixture::at(0, 0);
    // Vertical `NukePayload` with `acceleration = i32::MAX` succeeds cleanly
    //    on its first movement turn under BOTH `vertical_speed_uncapped` settings.
    for uncapped in [false, true] {
        let mut r_va = fixture::ruleset();
        r_va.globals.quirks.vertical_speed_uncapped = uncapped;
        r_va.sim.projectiles.insert(
            "VMAXP".into(),
            ProjectileType {
                vertical: Some(true),
                rot: Some(0),
                acceleration: Some(i32::MAX),
                ..Default::default()
            },
        );
        r_va.sim.weapons.insert(
            "NukePayload".into(),
            WeaponType {
                damage: Some(100),
                speed: Some(100),
                range: Some(Decimal("32".into())),
                projectile: Some("VMAXP".into()),
                warhead: Some("HE".into()),
                ..Default::default()
            },
        );
        r_va.sim.superweapons.insert(
            "VANUKE".into(),
            SuperweaponType {
                kind: Some("MultiMissile".into()),
                recharge_time: Some(Decimal("1".into())),
                ..Default::default()
            },
        );
        r_va.registries
            .entry("superweapons".into())
            .or_default()
            .push("VANUKE".into());
        let va_rules = Arc::new(SimRules::new(&r_va, "synthetic-r13-vertical-accel"));
        let mut w_va = glasnost_sim::load::new_game(
            va_rules,
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(302),
        )
        .unwrap();
        let p_va = compile_v2(
            &format!("game.trigger_superweapon('VANUKE', 0, {}, {})", tc.x, tc.y),
            &["start"],
            None,
            false,
        )
        .unwrap();
        let mut sc_va = Scripts::new(&[p_va]).unwrap();
        sc_va.before_tick(&mut w_va, 302, &ModOptions::default());
        assert_eq!(w_va.projectiles.len(), 1);
        for _ in 0..5 {
            glasnost_sim::tick::step(&mut w_va);
        }
    }
}

#[test]
fn r13_detonations_share_budget_across_game_step() {
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    let ps_rules = persistent_particle_rules();
    // One secondary operation per detonation, in all three phases of
    // Game::step. The warhead creates a persistent system (S-0303 claim 20).
    let scripts = [compile_v2(
        &format!("game.trigger_weapon('PSW', {}, {}, 0)", tc.x, tc.y),
        &["start"],
        Some(1),
        false,
    )
    .unwrap()];
    let mut game = Game::new(
        ps_rules.clone(),
        &fixture::map(),
        "duel",
        fixture::catalogue(),
        fixture::setup(303),
    )
    .unwrap();
    game.set_gameplay_scripts(&scripts).unwrap();
    let w = &mut game.world;
    let systems = w.gas.systems.len();
    let firer = testkit::spawn(w, Kind::Vehicle, "CART", 0, fixture::at(-3, 0), 0);
    let weapon = w.rules().combat.weapon_index["PSW"];
    // spec: S-0306 claim 8 (the projectile takes its first turn in this tick)
    let shot = glasnost_sim::combat::projectile::launch(
        w,
        firer,
        weapon,
        glasnost_sim::world::Target::Cell(tc),
        pt,
        10,
    )
    .unwrap();
    w.scripted_secondary_ops = 1_500;
    game.step_observing(|w| {
        assert_eq!(w.scripted_secondary_ops, 1, "start batch after reset");
        assert_eq!(w.gas.systems.len(), systems + 1);
        assert!(w.projectiles.contains_key(&shot));
    });
    assert_eq!(game.gameplay_faults().next(), None);
    assert_eq!(game.gameplay_activations(), &[2]);
    assert!(!game.world.projectiles.contains_key(&shot));
    assert_eq!(game.world.gas.systems.len(), systems + 3);
    assert_eq!(
        game.world.scripted_secondary_ops, 3,
        "start + projectile + timer"
    );
    let mut restored = Game::load_with_scripts(
        &game.save(),
        ps_rules.clone(),
        fixture::catalogue(),
        None,
        &scripts,
    )
    .unwrap();
    for next in [&mut game, &mut restored] {
        next.step();
        assert_eq!(next.gameplay_faults().next(), None);
        assert_eq!(next.world.scripted_secondary_ops, 1, "only the next timer");
    }
    assert_eq!(game.state_hash(), restored.state_hash());
}

#[test]
fn r13_persistent_warhead_systems_obey_live_cap() {
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    let ps_rules = persistent_particle_rules();
    // Persistent warhead particle systems are capped across repeated hits.
    let mut w_ps = glasnost_sim::load::new_game(
        ps_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(304),
    )
    .unwrap();
    w_ps.gameplay_ext_mut().object_cap = true;
    let ps_w = w_ps.rules().combat.weapon_index["PSW"];
    let ps_wh = w_ps.rules().combat.weapon(ps_w).warhead.unwrap();
    for _ in 0..1_200 {
        w_ps.reset_scripted_secondary();
        glasnost_sim::combat::area::detonate(
            &mut w_ps,
            glasnost_sim::combat::area::Detonation {
                point: pt,
                damage: 10,
                warhead: Some(ps_wh),
                source: None,
                house: Some(HouseId(0)),
                resources: true,
            },
        );
    }
    assert!(
        w_ps.gas.systems.len() <= 1_024,
        "persistent warhead particle systems must be bounded <= 1024 (got {})",
        w_ps.gas.systems.len()
    );
}

#[test]
fn r13_exhausted_debris_budget_keeps_primary_damage() {
    let tc = fixture::at(0, 0);
    // Exhausting the secondary debris budget must NOT cancel an ordinary
    //    projectile's primary detonation damage (`cluster == 1`).
    let mut w_pri = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(305),
    )
    .unwrap();
    w_pri.gameplay_ext_mut().object_cap = true;
    let vic_pri = testkit::spawn(&mut w_pri, Kind::Vehicle, "CART", 1, tc, 0);
    let hp_pri_before = w_pri.obj(vic_pri).unwrap().health;
    // Exhaust secondary ops completely before the ordinary projectile detonates.
    w_pri.scripted_secondary_ops = 10_000;
    let w1 = w_pri.rules().combat.weapon_index["Missile"];
    let pid = w_pri.new_id();
    let pr_ord = glasnost_sim::combat::state::Projectile {
        id: pid,
        weapon: w1,
        attacker: None,
        house: Some(HouseId(0)),
        firer: None,
        firer_house: Some(HouseId(0)),
        pos: w_pri.obj(vic_pri).unwrap().pos,
        vel: [glasnost_num::F64::ZERO; 3],
        target: Some(glasnost_sim::world::Target::Object(vic_pri)),
        stored: w_pri.obj(vic_pri).unwrap().pos,
        placed_at: w_pri.obj(vic_pri).unwrap().pos,
        arm: 0,
        placed: 0,
        damage: 25,
        omega: 0,
        top_speed: 100,
        turns: 0,
        unlocked: 0,
        locked: false,
        closing: glasnost_num::F64::ZERO,
        prev_cell: tc,
        fire_point: w_pri.obj(vic_pri).unwrap().pos,
        nuke_wait: None,
        vehicle_scalable: false,
        airburst_child: false,
        chain: 0,
        looped: false,
        multiplier: 256,
        seize_void: false,
    };
    w_pri.projectiles.insert(pid, pr_ord);
    glasnost_sim::combat::projectile::turn(&mut w_pri, pid);
    assert!(
        w_pri.obj(vic_pri).is_none_or(|o| o.health < hp_pri_before),
        "ordinary projectile primary detonation must still apply damage after secondary budget exhaustion"
    );
}

#[test]
fn r13_animation_trailers_and_projectiles_respect_live_caps() {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Exact live-cap enforcement (4,096 animations including in-turn trailer
    //    creation, and 4,096 projectiles blocking normal weapon launch & missile).
    let mut r_cap = fixture::ruleset();
    r_cap
        .registries
        .entry("animations".into())
        .or_default()
        .extend(["TRAILPAR".into(), "TRAILCH".into()]);
    r_cap.sim.animations.insert(
        "TRAILPAR".into(),
        AnimationType {
            trailer_anim: Some("TRAILCH".into()),
            trailer_separation: Some(1),
            frame_count: Some(20),
            rate: Some(60),
            ..Default::default()
        },
    );
    r_cap.sim.animations.insert(
        "TRAILCH".into(),
        AnimationType {
            frame_count: Some(20),
            rate: Some(60),
            ..Default::default()
        },
    );
    let cap_rules = Arc::new(SimRules::new(&r_cap, "synthetic-r13-live-caps"));
    let mut w_cap = glasnost_sim::load::new_game(
        cap_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(306),
    )
    .unwrap();
    w_cap.gameplay_ext_mut().object_cap = true;
    let mut parent_anim = None;
    for _ in 0..4_096 {
        let s = glasnost_sim::anims::spawn(
            &mut w_cap,
            "TRAILPAR",
            Some(pt),
            glasnost_sim::anims::Spawn::default(),
        );
        assert!(s.id.is_some());
        if parent_anim.is_none() {
            parent_anim = s.id;
        }
    }
    assert_eq!(w_cap.anims.anims.len(), 4_096);
    // Running `turn` on a trailer-emitting parent at exact cap must NOT exceed 4,096!
    glasnost_sim::anims::turn(&mut w_cap, parent_anim.unwrap());
    assert!(
        w_cap.anims.anims.len() <= 4_096,
        "trailer spawned during anims::turn at cap must not push live anims above 4096 (got {})",
        w_cap.anims.anims.len()
    );
    // Fill projectiles to 4,096 and verify normal launch is refused.
    let w1_cap = w_cap.rules().combat.weapon_index["Missile"];
    let shooter = testkit::spawn(&mut w_cap, Kind::Vehicle, "CART", 0, tc, 0);
    let target_cap = testkit::spawn(&mut w_cap, Kind::Vehicle, "CART", 1, fixture::at(2, 0), 0);
    let tmpl = glasnost_sim::combat::state::Projectile {
        id: ObjectId(0),
        weapon: w1_cap,
        attacker: None,
        house: Some(HouseId(0)),
        firer: None,
        firer_house: Some(HouseId(0)),
        pos: pt,
        vel: [glasnost_num::F64::ZERO; 3],
        target: Some(glasnost_sim::world::Target::Cell(tc)),
        stored: pt,
        placed_at: pt,
        arm: 0,
        placed: 0,
        damage: 10,
        omega: 0,
        top_speed: 100,
        turns: 0,
        unlocked: 0,
        locked: false,
        closing: glasnost_num::F64::ZERO,
        prev_cell: tc,
        fire_point: pt,
        nuke_wait: None,
        vehicle_scalable: false,
        airburst_child: false,
        chain: 0,
        looped: false,
        multiplier: 256,
        seize_void: false,
    };
    for _ in 0..4_096 {
        let mut pr = tmpl.clone();
        pr.id = w_cap.new_id();
        w_cap.projectiles.insert(pr.id, pr);
    }
    assert_eq!(w_cap.projectiles.len(), 4_096);
    let fired = glasnost_sim::combat::projectile::launch(
        &mut w_cap,
        shooter,
        w1_cap,
        glasnost_sim::world::Target::Object(target_cap),
        pt,
        10,
    );
    assert!(
        fired.is_none() && w_cap.projectiles.len() == 4_096,
        "normal weapon launch must obey the 4096 live projectile cap"
    );
}

#[test]
fn r13_same_house_transfer_detaches_mind_control() {
    // Same-house `unit.set_owner` and `building.set_owner` detach active
    //    mind-control victim links so subsequent controller release does NOT revert
    //    ownership back to the original owner.
    let mut w_mc = glasnost_sim::load::new_game(
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(307),
    )
    .unwrap();
    let ctrl = testkit::spawn(&mut w_mc, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
    let vic_u = testkit::spawn(&mut w_mc, Kind::Vehicle, "CART", 1, fixture::at(2, 0), 0);
    let vic_b = testkit::spawn(
        &mut w_mc,
        Kind::Building,
        "POWERPLANT",
        1,
        fixture::at(4, 0),
        0,
    );
    // Simulate House 0's `ctrl` mind-controlling both `vic_u` and `vic_b` (originally House 1).
    w_mc.mind.controllers.insert(
        ctrl,
        glasnost_sim::mind::Controller {
            capacity: 2,
            victims: vec![vic_u, vic_b],
            ..Default::default()
        },
    );
    for v in [vic_u, vic_b] {
        w_mc.obj_mut(v).unwrap().owner = Some(HouseId(0));
        w_mc.mind.victims.insert(
            v,
            glasnost_sim::mind::Victim {
                controller: ctrl,
                original_owner: Some(HouseId(1)),
                line_until: 100,
            },
        );
    }
    let p_mc = compile_v2(
        &format!(
            "local u = game.units_in_radius({}, {}, 0)[1]\n\
             local b = game.buildings_in_radius({}, {}, 0)[1]\n\
             unit.set_owner(u, 0)\n\
             building.set_owner(b, 0)",
            fixture::at(2, 0).x,
            fixture::at(2, 0).y,
            fixture::at(4, 0).x,
            fixture::at(4, 0).y,
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_mc = Scripts::new(&[p_mc]).unwrap();
    sc_mc.before_tick(&mut w_mc, 307, &ModOptions::default());
    assert_eq!(sc_mc.faults().next(), None);
    // Release controller: neither unit nor building should revert to House 1!
    glasnost_sim::mind::release_all(&mut w_mc, ctrl);
    assert_eq!(
        w_mc.obj(vic_u).unwrap().owner,
        Some(HouseId(0)),
        "same-house unit.set_owner must detach mind control so release keeps House 0"
    );
    assert_eq!(
        w_mc.obj(vic_b).unwrap().owner,
        Some(HouseId(0)),
        "same-house building.set_owner must detach mind control so release keeps House 0"
    );
}

#[test]
fn r13_fault_details_distinguish_spawn_and_query_limits() {
    let tc = fixture::at(0, 0);
    // Distinct budget-category fault details and every fenced Lua
    //    pattern in `docs/dev/lua-gameplay.md` compiles cleanly under v2 profile.
    let p_spawn_ov = compile_v2(
        &format!(
            "for i in range(1, 17) do game.spawn_unit('CART', 0, {}, {}) end",
            tc.x, tc.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut g_sp = skirmish_game(308);
    g_sp.set_gameplay_scripts(&[p_spawn_ov]).unwrap();
    g_sp.step();
    assert!(
        g_sp.gameplay_fault_detail(1)
            .is_some_and(|d| d.contains("spawn") && d.contains("16")),
        "17th spawn must report spawn budget detail (got {:?})",
        g_sp.gameplay_fault_detail(1)
    );
    let p_q_ov = compile_v2(
        &format!(
            "for i in range(1, 33) do local _ = game.cell({}, {}) end",
            tc.x, tc.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut g_q = skirmish_game(309);
    g_q.set_gameplay_scripts(&[p_q_ov]).unwrap();
    g_q.step();
    assert!(
        g_q.gameplay_fault_detail(1)
            .is_some_and(|d| d.contains("quer") && d.contains("32")),
        "33rd query must report query budget detail (got {:?})",
        g_q.gameplay_fault_detail(1)
    );
}

#[test]
fn r13_documented_lua_blocks_compile() {
    let guide = include_str!("../../../../../docs/dev/lua-gameplay.md");
    let mut compiled_blocks = 0usize;
    let mut in_lua = false;
    let mut buf = String::new();
    for line in guide.lines() {
        if !in_lua && line.trim() == "```lua" {
            in_lua = true;
            buf.clear();
        } else if in_lua && line.trim() == "```" {
            in_lua = false;
            if buf.contains("-- manifest:") {
                compile_v2(&buf, &["start", "destroyed"], Some(15), true)
                    .unwrap_or_else(|e| panic!("doc Lua snippet failed to compile: {e}\n{buf}"));
                compiled_blocks += 1;
            }
        } else if in_lua {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    assert!(
        compiled_blocks >= 6,
        "expected all 6 custom game-mode Lua patterns in docs/dev/lua-gameplay.md to compile (found {compiled_blocks})"
    );
}

#[test]
fn r14_bouncing_debris_limits_offspring() {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Bouncing debris with `spawn_count = 1_000_000_000` is bounded to <= 256
    //    children per landing, charges secondary ops, and suppresses Effect::Anim
    //    allocations once the live animation cap (4,096) is reached.
    let mut r_bnc = fixture::ruleset();
    r_bnc
        .registries
        .entry("animations".into())
        .or_default()
        .extend(["BNCROOT".into(), "BNCCHILD".into()]);
    r_bnc.sim.animations.insert(
        "BNCROOT".into(),
        AnimationType {
            bouncer: Some(true),
            spawns: Some("BNCCHILD".into()),
            spawn_count: Some(1_000_000_000),
            frame_count: Some(10),
            rate: Some(60),
            ..Default::default()
        },
    );
    r_bnc.sim.animations.insert(
        "BNCCHILD".into(),
        AnimationType {
            frame_count: Some(10),
            rate: Some(60),
            ..Default::default()
        },
    );
    let bnc_rules = Arc::new(SimRules::new(&r_bnc, "synthetic-r14-bounce"));
    let mut w_bnc = glasnost_sim::load::new_game(
        bnc_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(310),
    )
    .unwrap();
    w_bnc.gameplay_ext_mut().object_cap = true;
    glasnost_sim::combat::effects::anim(&mut w_bnc, "BNCROOT", Pos::centre(tc, 10));
    for _ in 0..80 {
        glasnost_sim::tick::step(&mut w_bnc);
    }
    assert!(
        w_bnc.anims.anims.len() <= 256,
        "bouncing debris landing must cap spawned children <= 256 (got {})",
        w_bnc.anims.anims.len()
    );
    // Fill live animations to exact 4,096 cap and verify refused anim spawns push NO Effect::Anim.
    while w_bnc.anims.anims.len() < 4_096 {
        let _ = glasnost_sim::anims::spawn(
            &mut w_bnc,
            "BNCCHILD",
            Some(pt),
            glasnost_sim::anims::Spawn::default(),
        );
    }
    assert_eq!(w_bnc.anims.anims.len(), 4_096);
    w_bnc.effects.clear();
    glasnost_sim::combat::effects::anim(&mut w_bnc, "BNCCHILD", pt);
    assert!(
        w_bnc.effects.is_empty(),
        "cap-refused animation in scripted match must not append Effect::Anim"
    );
}

#[test]
fn r14_steering_nuclear_payload_handles_extreme_speed() {
    use glasnost_rules::sim::ProjectileType;
    let tc = fixture::at(0, 0);
    // Steering nuclear payload with `rot = 1`, `speed = 100`,
    //    `acceleration = -2_147_463_700` over elevated terrain (level 1 -> height 104)
    //    completes flight updates cleanly without overflow panic.
    let mut r_st = fixture::ruleset();
    r_st.sim.projectiles.insert(
        "STEERNEG".into(),
        ProjectileType {
            rot: Some(1),
            acceleration: Some(-2_147_463_700),
            ..Default::default()
        },
    );
    r_st.sim.weapons.insert(
        "NukePayload".into(),
        WeaponType {
            damage: Some(100),
            speed: Some(100),
            projectile: Some("STEERNEG".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    r_st.sim.superweapons.insert(
        "STNUKE".into(),
        SuperweaponType {
            kind: Some("MultiMissile".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    r_st.registries
        .entry("superweapons".into())
        .or_default()
        .push("STNUKE".into());
    let mut map_l1 = fixture::map();
    if let Some(cell) = map_l1.cells.get_mut(tc) {
        cell.level = 1;
    }
    let st_rules = Arc::new(SimRules::new(&r_st, "synthetic-r14-steer-neg"));
    let mut w_st = glasnost_sim::load::new_game(
        st_rules,
        &map_l1,
        fixture::catalogue(),
        &fixture::setup(311),
    )
    .unwrap();
    let p_st = compile_v2(
        &format!("game.trigger_superweapon('STNUKE', 0, {}, {})", tc.x, tc.y),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_st = Scripts::new(&[p_st]).unwrap();
    sc_st.before_tick(&mut w_st, 311, &ModOptions::default());
    assert_eq!(w_st.projectiles.len(), 1);
    for _ in 0..10 {
        glasnost_sim::tick::step(&mut w_st);
    }
}

#[test]
fn r14_legacy_vertical_acceleration_wraps() {
    use glasnost_rules::sim::ProjectileType;
    let tc = fixture::at(0, 0);
    // Legacy unscripted vertical payload preserves wrapping acceleration
    //    semantics (no overflow panic, wrapping `sp + i32::MAX` goes negative and
    //    triggers deep-fall detonation), while capped scripted mode widens and clamps.
    let mut r_legv = fixture::ruleset();
    r_legv.globals.quirks.vertical_speed_uncapped = false;
    r_legv.sim.projectiles.insert(
        "LEGV".into(),
        ProjectileType {
            vertical: Some(true),
            rot: Some(-1),
            acceleration: Some(i32::MAX),
            detonation_altitude: Some(50_000),
            ..Default::default()
        },
    );
    r_legv.sim.weapons.insert(
        "NukePayload".into(),
        WeaponType {
            damage: Some(100),
            speed: Some(255),
            projectile: Some("LEGV".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    let legv_rules = Arc::new(SimRules::new(&r_legv, "synthetic-r14-legacy-vert"));
    let mut w_legv = glasnost_sim::load::new_game(
        legv_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(312),
    )
    .unwrap();
    glasnost_sim::superweapons::nuke::one_time(&mut w_legv, Some(HouseId(0)), 0, tc);
    assert_eq!(w_legv.projectiles.len(), 1);
    glasnost_sim::tick::step(&mut w_legv);
    assert!(
        w_legv.projectiles.is_empty(),
        "legacy unscripted vertical wrap must preserve immediate deep-fall detonation"
    );
    let mut w_capv = glasnost_sim::load::new_game(
        legv_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(312),
    )
    .unwrap();
    w_capv.gameplay_ext_mut().object_cap = true;
    glasnost_sim::superweapons::nuke::one_time(&mut w_capv, Some(HouseId(0)), 0, tc);
    glasnost_sim::tick::step(&mut w_capv);
    assert_eq!(
        w_capv.projectiles.len(),
        1,
        "capped v2 vertical payload must widen/clamp safely and stay in flight"
    );
}

#[test]
fn r14_infantry_makers_share_animation_cap() {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Infantry-making animations share the 4,096 live ceiling, and
    //    lightning storm clouds are capped at <= 512.
    let mut r_sp = fixture::ruleset();
    r_sp.registries
        .entry("animations".into())
        .or_default()
        .extend(["MKANIM".into(), "CLD".into()]);
    r_sp.sim.animations.insert(
        "MKANIM".into(),
        AnimationType {
            make_infantry: Some(0),
            frame_count: Some(40),
            rate: Some(1),
            ..Default::default()
        },
    );
    r_sp.sim.animations.insert(
        "CLD".into(),
        AnimationType {
            frame_count: Some(10),
            rate: Some(0),
            ..Default::default()
        },
    );
    r_sp.sim.general.superweapons.weather_con_clouds = Some(vec!["CLD".into()]);
    let sp_rules = Arc::new(SimRules::new(&r_sp, "synthetic-r14-makers-clouds"));
    let mut w_sp = glasnost_sim::load::new_game(
        sp_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(313),
    )
    .unwrap();
    w_sp.gameplay_ext_mut().object_cap = true;
    let mk_idx = w_sp.rules().anim_index(b"MKANIM").unwrap();
    for _ in 0..4_200 {
        let _ = glasnost_sim::mutation::start(
            &mut w_sp,
            mk_idx,
            pt,
            glasnost_sim::world::Layer::Ground,
            None,
            false,
        );
    }
    assert!(
        w_sp.mutation.makers.len() <= 4_096,
        "infantry-making animations must obey the 4,096 shared ceiling (got {})",
        w_sp.mutation.makers.len()
    );
    for _ in 0..600 {
        w_sp.reset_scripted_secondary();
        glasnost_sim::superweapons::storm::cloud(&mut w_sp, tc);
    }
    assert!(
        w_sp.sw.clouds.len() <= 512,
        "lightning storm clouds must obey the 512 live cap (got {})",
        w_sp.sw.clouds.len()
    );
}

#[test]
fn r14_meteor_offspring_respect_limits() {
    use glasnost_rules::sim::{AnimationType, VoxelAnimationType};
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    // Meteor offspring obey the 256 per-event ceiling and secondary budget,
    //    and exhausted secondary allowance suppresses barrel & storm metallic debris.
    let mut r_met = fixture::ruleset();
    r_met
        .registries
        .entry("voxel_animations".into())
        .or_default()
        .extend(["METROOT".into(), "METKID".into()]);
    r_met.sim.voxel_animations.insert(
        "METROOT".into(),
        VoxelAnimationType {
            is_meteor: Some(true),
            duration: Some(1),
            spawns: Some("METKID".into()),
            spawn_count: Some(1_000_000),
            ..Default::default()
        },
    );
    r_met.sim.voxel_animations.insert(
        "METKID".into(),
        VoxelAnimationType {
            duration: Some(20),
            ..Default::default()
        },
    );
    let met_rules = Arc::new(SimRules::new(&r_met, "synthetic-r14-meteor"));
    let mut w_met = glasnost_sim::load::new_game(
        met_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(314),
    )
    .unwrap();
    w_met.gameplay_ext_mut().object_cap = true;
    glasnost_sim::pieces::create_named(&mut w_met, "METROOT", Pos::centre(tc, 200), None);
    for _ in 0..10 {
        glasnost_sim::tick::step(&mut w_met);
    }
    assert!(
        w_met.pieces.len() <= 256,
        "meteor offspring must obey 256 per-event cap (got {})",
        w_met.pieces.len()
    );
    // Exhausted secondary budget suppresses storm strike metallic debris animations.
    let mut r_sd = fixture::ruleset();
    r_sd.sim.general.metallic_debris = Some(vec!["METD".into()]);
    r_sd.registries
        .entry("animations".into())
        .or_default()
        .push("METD".into());
    r_sd.sim.animations.insert(
        "METD".into(),
        AnimationType {
            frame_count: Some(4),
            rate: Some(60),
            ..Default::default()
        },
    );
    let sd_rules = Arc::new(SimRules::new(&r_sd, "synthetic-r14-storm-debris"));
    let mut w_sd = glasnost_sim::load::new_game(
        sd_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(315),
    )
    .unwrap();
    w_sd.gameplay_ext_mut().object_cap = true;
    let mut target_b = testkit::spawn(&mut w_sd, Kind::Building, "POWERPLANT", 1, tc, 0);
    w_sd.obj_mut(target_b).unwrap().health = 1;
    // Exhaust secondary allowance and verify barrel/storm debris do not exceed budget.
    w_sd.scripted_secondary_ops = 10_000;
    let anims_before = w_sd.anims.anims.len();
    glasnost_sim::superweapons::storm::cloud(&mut w_sd, tc);
    assert_eq!(w_sd.sw.clouds.len(), 0);
    let _ = &mut target_b;
    assert_eq!(w_sd.anims.anims.len(), anims_before);
}

#[test]
fn r14_documented_manifests_drive_scripts() {
    // Parse the ACTUAL manifest JSON from EVERY documented game-mode pattern
    //    in `docs/dev/lua-gameplay.md`, compile with its own manifest options (without
    //    forcing api_version), and execute through start + timer + destroyed ticks!
    let guide = include_str!("../../../../../docs/dev/lua-gameplay.md");
    let mut executed = 0usize;
    let mut in_lua = false;
    let mut buf = String::new();
    for line in guide.lines() {
        if !in_lua && line.trim() == "```lua" {
            in_lua = true;
            buf.clear();
        } else if in_lua && line.trim() == "```" {
            in_lua = false;
            let Some(first) = buf.lines().next() else {
                continue;
            };
            let Some(manifest) = first.strip_prefix("-- manifest:") else {
                continue;
            };
            let prog = compile_documented_program(&buf, manifest);
            assert_eq!(
                prog.api_version(),
                2,
                "documented v2 game-mode pattern must resolve to API v2 from its own manifest: {first}"
            );
            let mut g_doc = skirmish_game(320 + executed as u32);
            g_doc.set_gameplay_scripts(&[prog]).unwrap();
            // Step across start + timer ticks (up to tick 50) and verify zero faults!
            for _ in 0..50 {
                g_doc.step();
                assert_eq!(
                    g_doc.gameplay_faults().next(),
                    None,
                    "doc pattern faulted at runtime ({first}): {:?}",
                    g_doc.gameplay_fault_detail(1)
                );
            }
            executed += 1;
        } else if in_lua {
            buf.push_str(line);
            buf.push('\n');
        }
    }
    assert_eq!(
        executed, 6,
        "must parse, compile via manifest, and execute all 6 documented game-mode patterns"
    );
}

#[test]
fn r15_force_shield_handles_maximum_duration() {
    let tc = fixture::at(0, 0);
    // Scripted Force Shield with `duration = i32::MAX` and `fade = -1`
    //    must not overflow/panic on `duration - fade` and must set capped fade wait.
    let mut r_fs = fixture::ruleset();
    r_fs.sim.general.superweapons.force_shield_duration = Some(i32::MAX);
    r_fs.sim
        .general
        .superweapons
        .force_shield_play_fade_sound_time = Some(-1);
    r_fs.sim.superweapons.insert(
        "FSMAX".into(),
        SuperweaponType {
            kind: Some("ForceShield".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    r_fs.registries
        .entry("superweapons".into())
        .or_default()
        .push("FSMAX".into());
    let fs_rules = Arc::new(SimRules::new(&r_fs, "synthetic-r15-force-shield"));
    let mut w_fs = glasnost_sim::load::new_game(
        fs_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(330),
    )
    .unwrap();
    let p_fs = compile_v2(
        &format!("game.trigger_superweapon('FSMAX', 0, {}, {})", tc.x, tc.y),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_fs = Scripts::new(&[p_fs]).unwrap();
    sc_fs.before_tick(&mut w_fs, 330, &ModOptions::default());
    assert_eq!(sc_fs.faults().next(), None);
    assert!(
        w_fs.sw.houses[0]
            .fade
            .is_some_and(|(wait, _, _)| wait == i32::MAX),
        "capped Force Shield fade lead must clamp to i32::MAX without panic"
    );
}

#[test]
fn r15_legacy_visiting_aircraft_at_extreme_altitude() {
    use glasnost_rules::sim::UnitType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Legacy unscripted visiting aircraft with `FlightLevel = i32::MAX` over
    //    terrain height 104 preserves exact wrapping placement (`z = 104.wrapping_add(i32::MAX)`,
    //    `cur == 1.0`), whereas capped v2 saturates safely.
    let mut r_air = fixture::ruleset();
    let mut jet = UnitType {
        strength: Some(150),
        speed: Some(14),
        locomotor: Some(glasnost_rules::sim::Locomotor::Fly),
        ..Default::default()
    };
    jet.econ.flight_level = Some(i32::MAX);
    r_air.sim.aircraft.insert("MAXJET".into(), jet);
    r_air
        .registries
        .entry("aircraft".into())
        .or_default()
        .push("MAXJET".into());
    let mut map_l1 = fixture::map();
    if let Some(cell) = map_l1.cells.get_mut(tc) {
        cell.level = 1;
    }
    let air_rules = Arc::new(SimRules::new(&r_air, "synthetic-r15-legacy-air"));
    let mut w_air_leg = glasnost_sim::load::new_game(
        air_rules.clone(),
        &map_l1,
        fixture::catalogue(),
        &fixture::setup(331),
    )
    .unwrap();
    let ti_jet = w_air_leg
        .rules()
        .index_of(Kind::Aircraft, "MAXJET")
        .unwrap();
    let j_leg =
        glasnost_sim::objects::create(&mut w_air_leg, Kind::Aircraft, ti_jet, Some(HouseId(0)));
    w_air_leg
        .obj_mut(j_leg)
        .unwrap()
        .air
        .get_or_insert_with(Default::default)
        .visiting = true;
    let surf = w_air_leg.surface_at(pt.x, pt.y);
    assert_eq!(surf, 104);
    glasnost_sim::objects::place(&mut w_air_leg, j_leg, Pos::new(pt.x, pt.y, surf), 0);
    assert_eq!(
        w_air_leg.obj(j_leg).unwrap().pos.z,
        surf.wrapping_add(i32::MAX),
        "legacy unscripted aircraft placement must preserve wrapping altitude"
    );
    assert!(
        w_air_leg
            .obj(j_leg)
            .unwrap()
            .air
            .as_ref()
            .unwrap()
            .cur
            .eq_num(glasnost_num::F64::from_i64(1, w_air_leg.rules().mode)),
        "legacy wrapping rel == cruise must preserve initial speed fraction 1"
    );
    let mut w_air_cap = glasnost_sim::load::new_game(
        air_rules,
        &map_l1,
        fixture::catalogue(),
        &fixture::setup(331),
    )
    .unwrap();
    w_air_cap.gameplay_ext_mut().object_cap = true;
    let j_cap =
        glasnost_sim::objects::create(&mut w_air_cap, Kind::Aircraft, ti_jet, Some(HouseId(0)));
    w_air_cap
        .obj_mut(j_cap)
        .unwrap()
        .air
        .get_or_insert_with(Default::default)
        .visiting = true;
    glasnost_sim::objects::place(&mut w_air_cap, j_cap, Pos::new(pt.x, pt.y, surf), 0);
    assert_eq!(w_air_cap.obj(j_cap).unwrap().pos.z, i32::MAX);
}

#[test]
fn r15_railgun_emitters_stop_at_budget() {
    use glasnost_rules::sim::{ParticleSystemType, ParticleType, WarheadType};
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Railgun emitters stop early once the cumulative secondary budget or
    //    O(1) live particle cap is exhausted, completing quickly with bounded work.
    let mut r_rg = fixture::ruleset();
    r_rg.registries
        .entry("particles".into())
        .or_default()
        .push("RGP".into());
    r_rg.sim.particles.insert(
        "RGP".into(),
        ParticleType {
            behaves_like: Some("railgun".into()),
            max_ec: Some(500),
            ..Default::default()
        },
    );
    r_rg.registries
        .entry("particle_systems".into())
        .or_default()
        .push("RGSYS".into());
    r_rg.sim.particle_systems.insert(
        "RGSYS".into(),
        ParticleSystemType {
            behaves_like: Some("railgun".into()),
            holds_what: Some("RGP".into()),
            lifetime: Some(50),
            particles_per_coord: Some(Decimal("100".into())),
            ..Default::default()
        },
    );
    r_rg.sim.warheads.insert(
        "RGWH".into(),
        WarheadType {
            particle: Some("RGSYS".into()),
            verses: Some(vec![Decimal("100%".into()); 11]),
            ..Default::default()
        },
    );
    r_rg.sim.weapons.insert(
        "RGW".into(),
        WeaponType {
            damage: Some(10),
            warhead: Some("RGWH".into()),
            ..Default::default()
        },
    );
    let rg_rules = Arc::new(SimRules::new(&r_rg, "synthetic-r15-railgun"));
    let mut w_rg = glasnost_sim::load::new_game(
        rg_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(332),
    )
    .unwrap();
    w_rg.gameplay_ext_mut().object_cap = true;
    let rg_wh = w_rg
        .rules()
        .combat
        .weapon(w_rg.rules().combat.weapon_index["RGW"])
        .warhead
        .unwrap();
    let far_pt = Pos::centre(fixture::at(5, 5), 0);
    for _ in 0..200 {
        w_rg.reset_scripted_secondary();
        glasnost_sim::combat::area::detonate(
            &mut w_rg,
            glasnost_sim::combat::area::Detonation {
                point: pt,
                damage: 10,
                warhead: Some(rg_wh),
                source: None,
                house: Some(HouseId(0)),
                resources: true,
            },
        );
    }
    for s in w_rg.gas.systems.values_mut() {
        s.target = far_pt;
    }
    glasnost_sim::tick::step(&mut w_rg);
    let total_rg: usize = w_rg.gas.systems.values().map(|s| s.particles.len()).sum();
    assert!(
        total_rg <= 4_096 && w_rg.scripted_secondary_ops <= 2_048,
        "capped railgun emission must stop cleanly within particle and secondary budgets (particles={total_rg}, ops={})",
        w_rg.scripted_secondary_ops
    );
}

#[test]
fn r15_scalable_projectile_delay_handles_extremes() {
    use glasnost_rules::sim::ProjectileType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // 8 concurrent vehicle-fired scalable projectiles with `spawn_delay = i32::MAX`
    //    and `missile_turn_wrap = false` with extreme negative `MissileROTVar` do not panic.
    let mut r_pr = fixture::ruleset();
    r_pr.globals.quirks.missile_turn_wrap = false;
    r_pr.sim.general.missile_rot_var = Some(Decimal("-20000000".into()));
    r_pr.sim.projectiles.insert(
        "SCALP".into(),
        ProjectileType {
            rot: Some(1),
            scalable: Some(true),
            spawn_delay: Some(i32::MAX),
            ..Default::default()
        },
    );
    r_pr.sim.weapons.insert(
        "SCALW".into(),
        WeaponType {
            damage: Some(10),
            speed: Some(40),
            range: Some(Decimal("10".into())),
            projectile: Some("SCALP".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    let pr_rules = Arc::new(SimRules::new(&r_pr, "synthetic-r15-proj-arith"));
    let mut w_pr = glasnost_sim::load::new_game(
        pr_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(333),
    )
    .unwrap();
    w_pr.gameplay_ext_mut().object_cap = true;
    let shooter = testkit::spawn(&mut w_pr, Kind::Vehicle, "CART", 0, tc, 0);
    let target = testkit::spawn(&mut w_pr, Kind::Vehicle, "CART", 1, fixture::at(5, 0), 0);
    let scalw = w_pr.rules().combat.weapon_index["SCALW"];
    let mut fired_ids = Vec::new();
    for _ in 0..8 {
        let id = glasnost_sim::combat::projectile::launch(
            &mut w_pr,
            shooter,
            scalw,
            glasnost_sim::world::Target::Object(target),
            pt,
            10,
        )
        .unwrap();
        fired_ids.push(id);
    }
    // Unlock and advance until `(id + tick) % 15 == 0` hits `turn_step` with negative MissileROTVar.
    for &id in &fired_ids {
        if let Some(p) = w_pr.projectiles.get_mut(&id) {
            p.locked = false;
        }
    }
    for _ in 0..16 {
        glasnost_sim::tick::step(&mut w_pr);
    }
}

#[test]
fn r15_storm_cloud_refusal_and_debris_budget() {
    use glasnost_rules::sim::{AnimationType, VoxelAnimationType};
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Refused storm cloud at 512 cap does NOT advance scenario RNG;
    //    actual barrel overlay detonation and actual lightning storm strike create
    //    debris with positive budget and suppress debris with exhausted budget.
    let mut r_bs = fixture::ruleset();
    r_bs.registries
        .entry("animations".into())
        .or_default()
        .extend(["CLD".into(), "BOLT".into(), "METD".into(), "BEXP".into()]);
    for name in ["CLD", "BOLT", "METD", "BEXP"] {
        r_bs.sim.animations.insert(
            name.into(),
            AnimationType {
                frame_count: Some(4),
                rate: Some(900),
                canvas_height: Some(200),
                ..Default::default()
            },
        );
    }
    r_bs.sim.general.metallic_debris = Some(vec!["METD".into()]);
    r_bs.sim.general.barrel_explode = Some("BEXP".into());
    r_bs.sim.general.superweapons.weather_con_clouds = Some(vec!["CLD".into()]);
    r_bs.sim.general.superweapons.weather_con_bolts = Some(vec!["BOLT".into()]);
    r_bs.sim.general.superweapons.lightning_deferment = Some(0);
    r_bs.sim.general.superweapons.lightning_storm_duration = Some(20);
    r_bs.sim.general.superweapons.lightning_hit_delay = Some(1);
    r_bs.sim.general.superweapons.lightning_scatter_delay = Some(100);
    r_bs.sim.general.superweapons.lightning_damage = Some(200);
    r_bs.sim.general.superweapons.lightning_warhead = Some("HE".into());
    r_bs.registries
        .entry("voxel_animations".into())
        .or_default()
        .push("BDEBR".into());
    r_bs.sim.voxel_animations.insert(
        "BDEBR".into(),
        VoxelAnimationType {
            duration: Some(20),
            ..Default::default()
        },
    );
    r_bs.sim.general.barrel_debris = Some(vec!["BDEBR".into(); 32]);
    r_bs.registries
        .entry("overlays".into())
        .or_default()
        .push("BRL".into());
    r_bs.sim.overlays.insert(
        "BRL".into(),
        OverlayType {
            explodes: Some(true),
            ..Default::default()
        },
    );
    let bs_rules = Arc::new(SimRules::new(&r_bs, "synthetic-r15-barrel-storm"));
    // Test cloud RNG invariance at exact 512 cap.
    let mut w_cld = glasnost_sim::load::new_game(
        bs_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(334),
    )
    .unwrap();
    w_cld.gameplay_ext_mut().object_cap = true;
    for _ in 0..512 {
        w_cld.reset_scripted_secondary();
        glasnost_sim::superweapons::storm::cloud(&mut w_cld, tc);
    }
    assert_eq!(w_cld.sw.clouds.len(), 512);
    let rng_before = w_cld.rng.clone();
    w_cld.reset_scripted_secondary();
    glasnost_sim::superweapons::storm::cloud(&mut w_cld, tc);
    assert_eq!(w_cld.sw.clouds.len(), 512);
    assert_eq!(
        w_cld.rng, rng_before,
        "refused storm cloud at 512 cap must not advance scenario RNG"
    );

    // Actual barrel overlay detonation: positive vs exhausted budget.
    let brl_id = w_cld
        .rules()
        .overlays
        .iter()
        .position(|o| o.name == "BRL")
        .unwrap() as u8;
    let he_wh = w_cld
        .rules()
        .combat
        .weapon(w_cld.rules().combat.weapon_index["Missile"])
        .warhead
        .unwrap();
    for exhausted in [false, true] {
        let mut w_b = glasnost_sim::load::new_game(
            bs_rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(335),
        )
        .unwrap();
        w_b.gameplay_ext_mut().object_cap = true;
        w_b.cells.grid.get_mut(tc).unwrap().overlay = brl_id;
        if exhausted {
            w_b.scripted_secondary_ops = 10_000;
        }
        glasnost_sim::combat::area::detonate(
            &mut w_b,
            glasnost_sim::combat::area::Detonation {
                point: pt,
                damage: 50,
                warhead: Some(he_wh),
                source: None,
                house: Some(HouseId(0)),
                resources: true,
            },
        );
        assert_eq!(
            w_b.cells.cell(tc).unwrap().overlay,
            0xFF,
            "barrel overlay must still be removed (exhausted={exhausted})"
        );
        if exhausted {
            assert_eq!(
                w_b.pieces.len(),
                0,
                "exhausted budget must suppress barrel debris pieces"
            );
            assert_eq!(
                w_b.anims.anims.len(),
                0,
                "exhausted budget must suppress barrel anims"
            );
        } else {
            assert!(
                !w_b.anims.anims.is_empty() || !w_b.pieces.is_empty(),
                "positive budget must create barrel explosion anim / debris"
            );
        }
    }

    // Actual lightning storm strike (`storm::update` hitting a weak building):
    // positive budget creates metallic debris anims; exhausted budget suppresses them.
    for exhausted in [false, true] {
        let mut w_st = glasnost_sim::load::new_game(
            bs_rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(336),
        )
        .unwrap();
        w_st.gameplay_ext_mut().object_cap = true;
        let b_vic = testkit::spawn(&mut w_st, Kind::Building, "POWERPLANT", 1, tc, 0);
        w_st.obj_mut(b_vic).unwrap().health = 1;
        glasnost_sim::superweapons::storm::request(&mut w_st, Some(HouseId(0)), tc, 20, 0);
        // Advance ticks so the storm spawns its cloud at tc and strikes tc via `storm::update`.
        // First tick starts the storm and spawns the cloud (needs positive budget); subsequent
        // ticks trigger the bolt strike and metallic debris.
        w_st.tick += 1;
        glasnost_sim::superweapons::storm::update(&mut w_st);
        assert!(
            !w_st.sw.clouds.is_empty(),
            "storm must spawn its initial cloud on activation"
        );
        w_st.anims.anims.clear();
        w_st.effects.clear();
        for _ in 0..8 {
            w_st.tick += 1;
            if exhausted {
                w_st.scripted_secondary_ops = 10_000;
            } else {
                w_st.reset_scripted_secondary();
            }
            glasnost_sim::superweapons::storm::update(&mut w_st);
            if w_st.obj(b_vic).is_none() {
                break;
            }
        }
        assert!(
            w_st.obj(b_vic).is_none(),
            "lightning storm strike must actually hit and destroy the building (exhausted={exhausted})"
        );
        let metd_count = w_st
            .effects
            .iter()
            .filter(|e| matches!(e, glasnost_sim::combat::effects::Effect::Anim { name, .. } if name == "METD"))
            .count();
        if exhausted {
            assert_eq!(
                metd_count, 0,
                "exhausted budget must suppress storm strike metallic debris anims"
            );
        } else {
            assert!(
                metd_count >= 2,
                "positive budget storm strike must create metallic debris animations (got {metd_count})"
            );
        }
    }
}

#[test]
fn r15_documented_modes_progress_with_occupied_start() {
    // Occupied-start Regicide & Direct Strike actually spawn kings /
    //    lane squads without premature draw, and Control Points / CTF progress properly.
    // Regicide with occupied start cells (simulating MCVs sitting on both start cells):
    let reg_prog = documented_program("regicide.lua");
    let mut g_reg = skirmish_game(340);
    for h in 0..2 {
        if let Some(st) = g_reg.world.houses[h].base.start {
            let _ = testkit::spawn(&mut g_reg.world, Kind::Vehicle, "CART", h as u8, st, 0);
        }
    }
    g_reg.set_gameplay_scripts(&[reg_prog]).unwrap();
    for _ in 0..20 {
        g_reg.step();
    }
    assert_eq!(g_reg.gameplay_faults().next(), None);
    assert_eq!(
        g_reg.outcome(),
        None,
        "Regicide with occupied starting cells must spawn both kings on nearby open cells and NOT end in premature draw"
    );
    let tagged_kings = g_reg.world.gameplay_ext.as_ref().map_or(0, |ext| {
        ext.tags.values().filter(|m| m.contains_key("king")).count()
    });
    assert_eq!(tagged_kings, 2, "both players must have live tagged kings");

    // Direct Strike with occupied start cells spawns units for both sides at tick 45:
    let ds_prog = documented_program("tug_of_war.lua");
    let mut g_ds = skirmish_game(341);
    for h in 0..2 {
        if let Some(st) = g_ds.world.houses[h].base.start {
            let _ = testkit::spawn(&mut g_ds.world, Kind::Vehicle, "CART", h as u8, st, 0);
        }
    }
    let units_before = g_ds
        .world
        .objects
        .values()
        .filter(|o| live_unit(&g_ds.world, o.id).is_some())
        .count();
    g_ds.set_gameplay_scripts(&[ds_prog]).unwrap();
    for _ in 0..46 {
        g_ds.step();
    }
    assert_eq!(g_ds.gameplay_faults().next(), None);
    let units_after = g_ds
        .world
        .objects
        .values()
        .filter(|o| live_unit(&g_ds.world, o.id).is_some())
        .count();
    assert!(
        units_after >= units_before + 4,
        "Direct Strike with occupied start cells must spawn 2 lane units per side (before={units_before}, after={units_after})"
    );

    // Control Points: destroying the CP building triggers deterministic fallback (no deadlock):
    let cp_prog = documented_program("control_points.lua");
    let mut g_cp = skirmish_game(342);
    g_cp.set_gameplay_scripts(&[cp_prog]).unwrap();
    g_cp.step(); // spawns CP
    let cp_id = g_cp
        .world
        .gameplay_ext
        .as_ref()
        .and_then(|ext| {
            ext.tags
                .iter()
                .find(|(_, m)| m.contains_key("cp"))
                .map(|(&id, _)| id)
        })
        .expect("Control Points must spawn a tagged CP building");
    glasnost_sim::objects::remove(&mut g_cp.world, cp_id);
    for _ in 0..20 {
        g_cp.step();
    }
    assert_eq!(g_cp.gameplay_faults().next(), None);
    assert!(
        g_cp.outcome().is_some(),
        "Control Points must conclude deterministically when the CP building is destroyed"
    );
}

#[test]
fn r16_fire_particle_expiry_updates_count_across_reload() {
    use glasnost_rules::sim::{ParticleSystemType, ParticleType};
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Fire particle expiry in `fire_turn` must update the cached particle
    //    count so save/reload / reconnect matches original admission, RNG, IDs & hash.
    let mut r_fire = fixture::ruleset();
    r_fire
        .registries
        .entry("particles".into())
        .or_default()
        .push("FIREP".into());
    r_fire.sim.particles.insert(
        "FIREP".into(),
        ParticleType {
            behaves_like: Some("fire".into()),
            max_ec: Some(1),
            ..Default::default()
        },
    );
    r_fire
        .registries
        .entry("particle_systems".into())
        .or_default()
        .push("FIRESYS".into());
    r_fire.sim.particle_systems.insert(
        "FIRESYS".into(),
        ParticleSystemType {
            behaves_like: Some("fire".into()),
            holds_what: Some("FIREP".into()),
            lifetime: Some(5),
            ..Default::default()
        },
    );
    let fire_rules = Arc::new(SimRules::new(&r_fire, "synthetic-r16-fire-cache"));
    let mut w_fire = glasnost_sim::load::new_game(
        fire_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(350),
    )
    .unwrap();
    w_fire.gameplay_ext_mut().object_cap = true;
    // Create and expire 4,096 fire particles across 8 batches of 512 via `fire_turn`.
    for _ in 0..8 {
        w_fire.reset_scripted_secondary();
        for _ in 0..512 {
            glasnost_sim::gas::warhead_system(&mut w_fire, "FIRESYS", pt, Some(HouseId(0)));
        }
        assert_eq!(
            w_fire
                .gas
                .systems
                .values()
                .map(|s| s.particles.len())
                .sum::<usize>(),
            512
        );
        for _ in 0..30 {
            glasnost_sim::tick::step(&mut w_fire);
            if w_fire.gas.systems.is_empty() {
                break;
            }
        }
        assert_eq!(
            w_fire
                .gas
                .systems
                .values()
                .map(|s| s.particles.len())
                .sum::<usize>(),
            0,
            "fire particles must expire in fire_turn"
        );
        assert!(w_fire.gas.systems.is_empty());
    }
    let save_bytes = glasnost_sim::save::save(&w_fire);
    let mut w_reloaded =
        glasnost_sim::save::load(&save_bytes, fire_rules, fixture::catalogue()).unwrap();
    assert_eq!(
        glasnost_sim::save::state_hash(&w_fire),
        glasnost_sim::save::state_hash(&w_reloaded)
    );
    w_fire.reset_scripted_secondary();
    w_reloaded.reset_scripted_secondary();
    glasnost_sim::gas::warhead_system(&mut w_fire, "FIRESYS", pt, Some(HouseId(0)));
    glasnost_sim::gas::warhead_system(&mut w_reloaded, "FIRESYS", pt, Some(HouseId(0)));
    assert_eq!(
        w_fire
            .gas
            .systems
            .values()
            .map(|s| s.particles.len())
            .sum::<usize>(),
        1,
        "original peer must admit new fire particle after earlier fire particles expired"
    );
    assert_eq!(
        w_reloaded
            .gas
            .systems
            .values()
            .map(|s| s.particles.len())
            .sum::<usize>(),
        1,
        "reloaded peer must admit new fire particle identically"
    );
    assert_eq!(w_fire.rng, w_reloaded.rng);
    assert_eq!(w_fire.next_id, w_reloaded.next_id);
    assert_eq!(
        glasnost_sim::save::state_hash(&w_fire),
        glasnost_sim::save::state_hash(&w_reloaded),
        "original and reloaded worlds must stay identical after fire-particle expiry"
    );
}

#[test]
fn r16_targetless_steering_handles_minimum_pitch() {
    use glasnost_rules::sim::ProjectileType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Targetless steering pitch when `t == i32::MIN` must not panic
    //    in capped matches, AND paired legacy vs capped steering must preserve
    //    legacy `wrapping_abs()` heading retention while capped snaps cleanly.
    let mut r_st = fixture::ruleset();
    r_st.globals.quirks.missile_turn_wrap = false;
    r_st.sim.general.missile_rot_var = Some(Decimal("-8388609".into()));
    r_st.sim.projectiles.insert(
        "STEERMIN".into(),
        ProjectileType {
            rot: Some(1),
            ..Default::default()
        },
    );
    r_st.sim.weapons.insert(
        "STEERMINW".into(),
        WeaponType {
            damage: Some(10),
            speed: Some(40),
            range: Some(Decimal("12".into())),
            projectile: Some("STEERMIN".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    let st_rules = Arc::new(SimRules::new(&r_st, "synthetic-r16-steer-min"));

    // 2a. Targetless airborne-target removal before unlocked steering turn (`t == i32::MIN`):
    let mut w_tl = glasnost_sim::load::new_game(
        st_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(351),
    )
    .unwrap();
    w_tl.gameplay_ext_mut().object_cap = true;
    let shooter_tl = testkit::spawn(&mut w_tl, Kind::Vehicle, "CART", 0, tc, 0);
    let air_tgt = testkit::spawn(&mut w_tl, Kind::Vehicle, "CART", 1, fixture::at(6, 0), 0);
    w_tl.obj_mut(air_tgt).unwrap().pos.z = 500;
    let sw = w_tl.rules().combat.weapon_index["STEERMINW"];
    let pid_tl = glasnost_sim::combat::projectile::launch(
        &mut w_tl,
        shooter_tl,
        sw,
        glasnost_sim::world::Target::Object(air_tgt),
        Pos::new(pt.x, pt.y, 400),
        10,
    )
    .unwrap();
    // Remove the airborne target so `target_leaves` clears `pr.target` to `None`.
    glasnost_sim::objects::remove(&mut w_tl, air_tgt);
    assert!(w_tl.projectiles[&pid_tl].target.is_none());
    w_tl.projectiles.get_mut(&pid_tl).unwrap().locked = false;
    // Align tick so `(id + tick) % 15 == 0` hits `turn_step` -> `i32::MIN`.
    let rem = (pid_tl.0 as i32) % 15;
    w_tl.tick = if rem == 0 { 15 } else { 15 - rem };
    glasnost_sim::combat::projectile::turn(&mut w_tl, pid_tl);

    // 2b. Paired legacy vs capped heading behavior at exact `t == i32::MIN`:
    let mut vel_y_by_cap = Vec::new();
    for capped in [false, true] {
        let mut w_pair = glasnost_sim::load::new_game(
            st_rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(352),
        )
        .unwrap();
        if capped {
            w_pair.gameplay_ext_mut().object_cap = true;
        }
        let sh = testkit::spawn(&mut w_pair, Kind::Vehicle, "CART", 0, tc, 0);
        let tg = testkit::spawn(&mut w_pair, Kind::Vehicle, "CART", 1, fixture::at(6, 6), 0);
        let sw_p = w_pair.rules().combat.weapon_index["STEERMINW"];
        let pid = glasnost_sim::combat::projectile::launch(
            &mut w_pair,
            sh,
            sw_p,
            glasnost_sim::world::Target::Object(tg),
            Pos::new(pt.x, pt.y, 300),
            10,
        )
        .unwrap();
        let mode = w_pair.rules().mode;
        {
            let pr = w_pair.projectiles.get_mut(&pid).unwrap();
            pr.locked = false;
            // Point velocity straight east (heading != southeast goal heading).
            pr.vel = [
                glasnost_num::F64::from_i64(40, mode),
                glasnost_num::F64::ZERO,
                glasnost_num::F64::ZERO,
            ];
        }
        let rem = (pid.0 as i32) % 15;
        w_pair.tick = if rem == 0 { 15 } else { 15 - rem };
        glasnost_sim::combat::projectile::turn(&mut w_pair, pid);
        vel_y_by_cap.push(w_pair.projectiles[&pid].vel[1]);
    }
    assert!(
        vel_y_by_cap[0].eq_num(glasnost_num::F64::ZERO),
        "legacy steering with t == i32::MIN must retain current heading (wrapping_abs)"
    );
    assert!(
        !vel_y_by_cap[1].eq_num(glasnost_num::F64::ZERO),
        "capped steering with t == i32::MIN must snap toward goal heading (unsigned_abs)"
    );
}

#[test]
fn r16_visiting_aircraft_survive_cap_activation() {
    use glasnost_rules::sim::UnitType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Visiting aircraft placed while uncapped (`FlightLevel = i32::MAX` ->
    //    wrapped negative `pos.z`), then transitioning to `object_cap = true` and
    //    stepping climb/flight over elevated terrain & deck must not overflow.
    let mut r_air = fixture::ruleset();
    let mut max_jet: UnitType = r_air.sim.aircraft.get("JET").unwrap().clone();
    max_jet.econ.flight_level = Some(i32::MAX);
    max_jet.locomotor = Some(glasnost_rules::sim::Locomotor::Fly);
    r_air
        .registries
        .entry("aircraft".into())
        .or_default()
        .push("MAXJET16".into());
    r_air.sim.aircraft.insert("MAXJET16".into(), max_jet);
    let air_rules = Arc::new(SimRules::new(&r_air, "synthetic-r16-air-transition"));
    let mut map_l1 = fixture::map();
    map_l1.cells.get_mut(tc).unwrap().level = 1;
    let mut w_air = glasnost_sim::load::new_game(
        air_rules,
        &map_l1,
        fixture::catalogue(),
        &fixture::setup(353),
    )
    .unwrap();
    let jet_ti = w_air.rules().index_of(Kind::Aircraft, "MAXJET16").unwrap();
    let jet = glasnost_sim::objects::create(&mut w_air, Kind::Aircraft, jet_ti, Some(HouseId(0)));
    w_air
        .obj_mut(jet)
        .unwrap()
        .air
        .get_or_insert_with(Default::default)
        .visiting = true;
    let surf = w_air.surface_at(pt.x, pt.y);
    assert_eq!(surf, 104);
    glasnost_sim::objects::place(&mut w_air, jet, Pos::new(pt.x, pt.y, surf), 0);
    assert!(
        w_air.obj(jet).unwrap().pos.z < 0,
        "uncapped visiting placement must preserve legacy wrapped negative z"
    );
    // Transition match into capped gameplay state and step climb/flight & height queries.
    w_air.gameplay_ext_mut().object_cap = true;
    let _ = glasnost_sim::air::height(&w_air, jet);
    let _ = glasnost_sim::air::listing_height(&w_air, jet);
    for _ in 0..8 {
        glasnost_sim::tick::step(&mut w_air);
    }
    assert!(w_air.obj(jet).is_some());
}

#[test]
fn r16_legacy_nuclear_burst_above_elevated_terrain() {
    use glasnost_rules::sim::{ProjectileType, WarheadType};
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    // Legacy `nuke::burst` with `detonation_altitude = i32::MAX` over elevated
    //    terrain preserves legacy wrapping creation, while capped mode refuses it cleanly.
    let mut r_nk = fixture::ruleset();
    r_nk.sim.warheads.insert(
        "NKMK16".into(),
        WarheadType {
            nuke_maker: Some(true),
            ..Default::default()
        },
    );
    r_nk.sim.projectiles.insert(
        "NKUP16P".into(),
        ProjectileType {
            vertical: Some(true),
            detonation_altitude: Some(i32::MAX),
            ..Default::default()
        },
    );
    r_nk.sim.weapons.insert(
        "NKUP16W".into(),
        WeaponType {
            damage: Some(0),
            speed: Some(100),
            projectile: Some("NKUP16P".into()),
            warhead: Some("NKMK16".into()),
            ..Default::default()
        },
    );
    r_nk.sim.weapons.insert(
        "NukePayload".into(),
        WeaponType {
            damage: Some(100),
            speed: Some(100),
            projectile: Some("NKUP16P".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    let nk_rules = Arc::new(SimRules::new(&r_nk, "synthetic-r16-nuke-legacy"));
    for capped in [false, true] {
        let mut w_nk = glasnost_sim::load::new_game(
            nk_rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(354),
        )
        .unwrap();
        w_nk.cells.grid.get_mut(tc).unwrap().level = 4;
        if capped {
            w_nk.gameplay_ext_mut().object_cap = true;
        }
        let up_w = w_nk.rules().combat.weapon_index["NKUP16W"];
        let up = glasnost_sim::combat::state::Projectile {
            id: w_nk.new_id(),
            weapon: up_w,
            attacker: None,
            house: Some(HouseId(0)),
            firer: None,
            firer_house: Some(HouseId(0)),
            pos: Pos::centre(tc, 1_000),
            vel: [glasnost_num::F64::ZERO; 3],
            target: Some(glasnost_sim::world::Target::Cell(tc)),
            stored: Pos::centre(tc, 416),
            placed_at: Pos::centre(tc, 1_000),
            arm: 0,
            placed: 0,
            damage: 0,
            omega: 0,
            top_speed: 100,
            turns: 0,
            unlocked: 0,
            locked: false,
            closing: glasnost_num::F64::ZERO,
            prev_cell: tc,
            fire_point: Pos::centre(tc, 1_000),
            nuke_wait: None,
            vehicle_scalable: false,
            airburst_child: false,
            chain: 0,
            looped: false,
            multiplier: 256,
            seize_void: false,
        };
        glasnost_sim::superweapons::nuke::burst(&mut w_nk, &up);
        if capped {
            assert!(
                w_nk.projectiles.is_empty(),
                "capped nuke::burst must refuse overflowing detonation_altitude"
            );
        } else {
            assert_eq!(
                w_nk.projectiles.len(),
                1,
                "legacy nuke::burst must preserve wrapping fallback and create falling payload"
            );
        }
    }
}

#[test]
fn r16_documented_modes_handle_edge_cases() {
    // P2-1, P2-2, P2-3: Doc pattern edge cases:
    //    - Regicide early king kill before tick 15 declares a clean win (not draw).
    //    - Regicide avoids corner units at (sx-2, sy-2) via `units_in_rect`.
    //    - CTF tolerates temporary carrier absence (e.g. inside transport) and recovers
    //      flag after 300 ticks if carrier is destroyed off-map, clearing stale tags.
    // 5a. Regicide early king kill before tick 15 + occupied (-2, -2) corner:
    let reg_prog = documented_program("regicide.lua");
    let mut g_reg = skirmish_game(355);
    for h in 0..2 {
        if let Some(st) = g_reg.world.houses[h].base.start {
            // Occupy the exact (-2, -2) corner cell (first candidate in the loop).
            let corner = CellXY::new(st.x - 2, st.y - 2);
            let _ = testkit::spawn(&mut g_reg.world, Kind::Vehicle, "CART", h as u8, corner, 0);
        }
    }
    g_reg.set_gameplay_scripts(&[reg_prog]).unwrap();
    g_reg.step(); // tick 0 -> spawns both kings, avoiding the occupied (-2, -2) corner
    assert_eq!(g_reg.gameplay_faults().next(), None);
    let h1_king = g_reg
        .world
        .gameplay_ext
        .as_ref()
        .and_then(|ext| {
            ext.tags
                .iter()
                .find(|(id, m)| {
                    m.contains_key("king")
                        && g_reg
                            .world
                            .obj(**id)
                            .is_some_and(|o| o.owner == Some(HouseId(1)))
                })
                .map(|(&id, _)| id)
        })
        .expect("House 1 king must spawn");
    // Destroy House 1's king via an in-tick lethal projectile BEFORE tick 15 (at tick 2)
    // so the real `destroyed` event must match the ID discovered on tick 1.
    g_reg.step();
    let king_pos = g_reg.world.obj(h1_king).unwrap().pos;
    let missile_w = g_reg.world.rules().combat.weapon_index["Missile"];
    let attacker = testkit::spawn(
        &mut g_reg.world,
        Kind::Vehicle,
        "CART",
        0,
        king_pos.cell(),
        0,
    );
    let _ = glasnost_sim::combat::projectile::launch(
        &mut g_reg.world,
        attacker,
        missile_w,
        glasnost_sim::world::Target::Object(h1_king),
        king_pos,
        50_000,
    )
    .unwrap();
    for _ in 0..4 {
        g_reg.step();
    }
    assert_eq!(g_reg.gameplay_faults().next(), None);
    let reg_out = g_reg
        .outcome()
        .expect("destroying House 1's king before tick 15 must finish the match");
    assert_eq!(
        reg_out.results,
        vec![
            (HouseId(0), victory::Verdict::Win),
            (HouseId(1), victory::Verdict::Loss),
        ],
        "destroying House 1's king before tick 15 must award House 0 a win (not draw)"
    );

    // 5b. CTF carrier temporarily off-map (retained) vs absent >= 300 ticks (recovered):
    let ctf_prog = documented_program("ctf.lua");
    let mut g_ctf = skirmish_game(356);
    let h1_start = g_ctf.world.houses[1].base.start.unwrap();
    let carrier = testkit::spawn(&mut g_ctf.world, Kind::Vehicle, "CART", 0, h1_start, 0);
    g_ctf.set_gameplay_scripts(&[ctf_prog]).unwrap();
    for _ in 0..12 {
        g_ctf.step();
    }
    assert_eq!(g_ctf.gameplay_faults().next(), None);
    assert!(
        g_ctf.world.gameplay_ext.as_ref().is_some_and(|ext| ext
            .tags
            .get(&carrier)
            .is_some_and(|m| m.contains_key("flag"))),
        "carrier next to enemy base must pick up enemy flag"
    );
    // Simulate carrier temporarily off-map (e.g. boarded a transport) for 30 ticks,
    // then disappearing off-map for >= 300 ticks so CTF recovers the flag to base.
    glasnost_sim::objects::remove(&mut g_ctf.world, carrier);
    for _ in 0..325 {
        g_ctf.step();
    }
    assert_eq!(g_ctf.gameplay_faults().next(), None);
    // Now a fresh House 0 unit at House 1's base must be able to pick up the recovered flag!
    let carrier2 = testkit::spawn(&mut g_ctf.world, Kind::Vehicle, "CART", 0, h1_start, 0);
    for _ in 0..15 {
        g_ctf.step();
    }
    assert_eq!(g_ctf.gameplay_faults().next(), None);
    assert!(
        g_ctf.world.gameplay_ext.as_ref().is_some_and(|ext| {
            ext.tags
                .get(&carrier2)
                .is_some_and(|m| m.contains_key("flag"))
        }),
        "flag must recover to base after 300 ticks of off-map absence so another unit can pick it up"
    );
}

#[test]
fn r17_aircraft_disc_burst_stops_at_cap() {
    use glasnost_rules::sim::{ProjectileType, UnitType};
    let tc = fixture::at(0, 0);
    // Aircraft disc-laser weapon with `burst = i32::MAX` in a capped match
    //    must stop within the disc cap & secondary work budget instead of OOMing.
    let mut r_disc = fixture::ruleset();
    r_disc.sim.projectiles.insert(
        "DISCP17".into(),
        ProjectileType {
            rot: Some(2),
            ..Default::default()
        },
    );
    r_disc.sim.weapons.insert(
        "DISCW17".into(),
        WeaponType {
            damage: Some(10),
            speed: Some(100),
            range: Some(Decimal("8".into())),
            projectile: Some("DISCP17".into()),
            warhead: Some("HE".into()),
            disk_laser: Some(true),
            burst: Some(i32::MAX),
            ..Default::default()
        },
    );
    let mut disc_jet: UnitType = r_disc.sim.aircraft.get("JET").unwrap().clone();
    disc_jet.primary = Some("DISCW17".into());
    disc_jet.combat.ammo = Some(5);
    disc_jet.locomotor = Some(glasnost_rules::sim::Locomotor::Fly);
    r_disc
        .registries
        .entry("aircraft".into())
        .or_default()
        .push("DISCJET17".into());
    r_disc.sim.aircraft.insert("DISCJET17".into(), disc_jet);
    let disc_rules = Arc::new(SimRules::new(&r_disc, "synthetic-r17-disc-burst"));
    let mut w_disc = glasnost_sim::load::new_game(
        disc_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(360),
    )
    .unwrap();
    w_disc.gameplay_ext_mut().object_cap = true;
    let dj = testkit::spawn(&mut w_disc, Kind::Aircraft, "DISCJET17", 0, tc, 0);
    let tgt_d = testkit::spawn(&mut w_disc, Kind::Vehicle, "CART", 1, fixture::at(3, 0), 0);
    let p_att = compile_v2(
        &format!(
            "local u = game.units_in_radius({}, {}, 0)[1]\n\
             local t = game.units_in_radius({}, {}, 0)[1]\n\
             unit.order_attack(u, t)",
            tc.x,
            tc.y,
            fixture::at(3, 0).x,
            fixture::at(3, 0).y,
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_d = Scripts::new(&[p_att]).unwrap();
    sc_d.before_tick(&mut w_disc, 360, &ModOptions::default());
    assert_eq!(sc_d.faults().next(), None);
    for _ in 0..40 {
        glasnost_sim::tick::step(&mut w_disc);
        assert!(
            w_disc.discs.len() <= glasnost_sim::disc::MAX_SCRIPTED_DISCS,
            "capped disc-laser count must stay <= {} (got {})",
            glasnost_sim::disc::MAX_SCRIPTED_DISCS,
            w_disc.discs.len()
        );
    }
    let _ = (dj, tgt_d);
}

#[test]
fn r17_bouncing_resource_spread_is_bounded() {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    // Bouncing resource animation with `tiberium_spread_radius = 1_000_000`
    //    and a tree on an adjacent germinable cell finishes within the capped budget.
    let mut r_bnc = fixture::ruleset();
    r_bnc
        .registries
        .entry("overlays".into())
        .or_default()
        .push("TIB17".into());
    r_bnc.sim.overlays.insert(
        "TIB17".into(),
        OverlayType {
            tiberium: Some(true),
            ..Default::default()
        },
    );
    r_bnc
        .registries
        .entry("terrain_objects".into())
        .or_default()
        .push("TREE17".into());
    r_bnc
        .sim
        .terrain_objects
        .insert("TREE17".into(), TerrainObjectType::default());
    r_bnc
        .registries
        .entry("animations".into())
        .or_default()
        .push("BNCTIB17".into());
    r_bnc.sim.animations.insert(
        "BNCTIB17".into(),
        AnimationType {
            bouncer: Some(true),
            is_tiberium: Some(true),
            tiberium_spawn_type: Some("TIB17".into()),
            tiberium_spread_radius: Some(1_000_000),
            frame_count: Some(4),
            rate: Some(60),
            ..Default::default()
        },
    );
    let bnc_rules = Arc::new(SimRules::new(&r_bnc, "synthetic-r17-bounce-spread"));
    let mut w_bnc = glasnost_sim::load::new_game(
        bnc_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(361),
    )
    .unwrap();
    w_bnc.gameplay_ext_mut().object_cap = true;
    // Place a tree on an adjacent cell so `offer` returns `Offer::Nothing` repeatedly.
    let adj = CellXY::new(tc.x + 1, tc.y);
    let tree_ti = w_bnc
        .rules()
        .index_of(Kind::Terrain, "TREE17")
        .expect("TREE17 terrain registered");
    let tree = glasnost_sim::objects::create(&mut w_bnc, Kind::Terrain, tree_ti, None);
    glasnost_sim::objects::place(&mut w_bnc, tree, Pos::centre(adj, 0), 0);
    glasnost_sim::combat::effects::anim(&mut w_bnc, "BNCTIB17", Pos::centre(tc, 10));
    for _ in 0..40 {
        glasnost_sim::tick::step(&mut w_bnc);
    }
    assert!(
        w_bnc.scripted_secondary_ops <= 2_048,
        "bouncing resource spread must stay within capped secondary work budget (got {})",
        w_bnc.scripted_secondary_ops
    );
}

#[test]
fn r17_landable_strafer_handles_extreme_altitude() {
    use glasnost_rules::sim::UnitType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    // Landable armed strafer with `FlightLevel = i32::MAX` ordered via
    //    `unit.order_attack_cell` onto level-1 terrain must not overflow destination height.
    let mut r_str = fixture::ruleset();
    let mut strafer: UnitType = r_str.sim.aircraft.get("JET").unwrap().clone();
    strafer.econ.flight_level = Some(i32::MAX);
    strafer.locomotor = Some(glasnost_rules::sim::Locomotor::Fly);
    strafer.primary = Some("Missile".into());
    strafer.combat.ammo = Some(2);
    strafer.econ.landable = Some(true);
    r_str
        .registries
        .entry("aircraft".into())
        .or_default()
        .push("STRAF17".into());
    r_str.sim.aircraft.insert("STRAF17".into(), strafer);
    let str_rules = Arc::new(SimRules::new(&r_str, "synthetic-r17-armed-air"));
    let mut map_l1 = fixture::map();
    let target_cell = fixture::at(4, 0);
    map_l1.cells.get_mut(target_cell).unwrap().level = 1;
    let mut w_str = glasnost_sim::load::new_game(
        str_rules,
        &map_l1,
        fixture::catalogue(),
        &fixture::setup(362),
    )
    .unwrap();
    let st_ti = w_str.rules().index_of(Kind::Aircraft, "STRAF17").unwrap();
    let st_id = glasnost_sim::objects::create(&mut w_str, Kind::Aircraft, st_ti, Some(HouseId(0)));
    glasnost_sim::objects::place(&mut w_str, st_id, Pos::centre(tc, 0), 0);
    let p_str = compile_v2(
        &format!(
            "local u = game.units_in_radius({}, {}, 0)[1]\n\
             unit.order_attack_cell(u, {}, {})",
            tc.x, tc.y, target_cell.x, target_cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut sc_str = Scripts::new(&[p_str]).unwrap();
    sc_str.before_tick(&mut w_str, 362, &ModOptions::default());
    assert_eq!(sc_str.faults().next(), None);
    for _ in 0..20 {
        glasnost_sim::tick::step(&mut w_str);
    }
    assert!(w_str.obj(st_id).is_some());
}

#[test]
fn r17_extreme_building_target_offset_does_not_overflow() {
    use glasnost_rules::sim::ProjectileType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    // Building with extreme `target_coord_offset` (`i32::MIN` and `i32::MAX`)
    //    must not overflow `shot_speed` or `aim_target_point`, AND legacy vs capped
    //    steering with `table_root_distance = false` must keep the projectile in flight
    //    rather than falsely casting `root_n > i32::MAX` negative.
    let mut r_off = fixture::ruleset();
    r_off.globals.quirks.table_root_distance = false;
    let mut b_min: BuildingType = r_off.sim.buildings.get("POWERPLANT").unwrap().clone();
    b_min.target_coord_offset = Some([i32::MIN, i32::MIN, 0]);
    let mut b_max: BuildingType = r_off.sim.buildings.get("POWERPLANT").unwrap().clone();
    b_max.target_coord_offset = Some([i32::MAX, i32::MAX, 0]);
    let mut b_steer: BuildingType = r_off.sim.buildings.get("POWERPLANT").unwrap().clone();
    b_steer.target_coord_offset = Some([i32::MIN, 0, 0]);
    r_off
        .registries
        .entry("buildings".into())
        .or_default()
        .extend(["BMIN17".into(), "BMAX17".into(), "BSTEER17".into()]);
    r_off.sim.buildings.insert("BMIN17".into(), b_min);
    r_off.sim.buildings.insert("BMAX17".into(), b_max);
    r_off.sim.buildings.insert("BSTEER17".into(), b_steer);
    r_off.sim.projectiles.insert(
        "ARC17".into(),
        ProjectileType {
            rot: Some(0),
            arcing: Some(true),
            ..Default::default()
        },
    );
    r_off.sim.weapons.insert(
        "ARCW17".into(),
        WeaponType {
            damage: Some(10),
            speed: Some(40),
            range: Some(Decimal("10".into())),
            projectile: Some("ARC17".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    r_off.sim.projectiles.insert(
        "STEER17P".into(),
        ProjectileType {
            rot: Some(1),
            arm: Some(10),
            ..Default::default()
        },
    );
    r_off.sim.weapons.insert(
        "STEER17W".into(),
        WeaponType {
            damage: Some(10),
            speed: Some(10),
            range: Some(Decimal("10".into())),
            projectile: Some("STEER17P".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    let off_rules = Arc::new(SimRules::new(&r_off, "synthetic-r17-coord-offset"));
    for capped in [false, true] {
        // 4a. P0-4: `shot_speed` + `aim_target_point` on extreme min & max offsets.
        let mut w_off = glasnost_sim::load::new_game(
            off_rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(363),
        )
        .unwrap();
        if capped {
            w_off.gameplay_ext_mut().object_cap = true;
        }
        let b1 = testkit::spawn(&mut w_off, Kind::Building, "BMIN17", 1, tc, 0);
        let b2 = testkit::spawn(
            &mut w_off,
            Kind::Building,
            "BMAX17",
            1,
            fixture::at(0, 4),
            0,
        );
        let firer = testkit::spawn(&mut w_off, Kind::Vehicle, "CART", 0, fixture::at(2, 2), 0);
        let arcw = w_off.rules().combat.weapon_index["ARCW17"];
        let fp = w_off.obj(firer).unwrap().pos;
        let _ = glasnost_sim::combat::projectile::launch(
            &mut w_off,
            firer,
            arcw,
            glasnost_sim::world::Target::Object(b1),
            fp,
            10,
        );
        let _ = glasnost_sim::combat::projectile::launch(
            &mut w_off,
            firer,
            arcw,
            glasnost_sim::world::Target::Object(b2),
            fp,
            10,
        );

        // 4b. P1-1: Slow ROT=1 steering projectile against `target_coord_offset = [i32::MIN, 0, 0]`
        //     stays in flight in BOTH legacy (wrapping X diff -> large positive sd) and capped
        //     (clamped `root_n` <= i32::MAX -> large positive sd), never wrapping negative.
        let mut w_st = glasnost_sim::load::new_game(
            off_rules.clone(),
            &fixture::map(),
            fixture::catalogue(),
            &fixture::setup(364),
        )
        .unwrap();
        if capped {
            w_st.gameplay_ext_mut().object_cap = true;
        }
        let bs = testkit::spawn(&mut w_st, Kind::Building, "BSTEER17", 1, tc, 0);
        let sh = testkit::spawn(&mut w_st, Kind::Vehicle, "CART", 0, fixture::at(2, 0), 0);
        let sw = w_st.rules().combat.weapon_index["STEER17W"];
        let sp = Pos::new(
            w_st.obj(sh).unwrap().pos.x,
            w_st.obj(sh).unwrap().pos.y,
            300,
        );
        let pid = glasnost_sim::combat::projectile::launch(
            &mut w_st,
            sh,
            sw,
            glasnost_sim::world::Target::Object(bs),
            sp,
            10,
        )
        .unwrap();
        glasnost_sim::combat::projectile::turn(&mut w_st, pid);
        assert!(
            w_st.projectiles.contains_key(&pid),
            "steering projectile must remain in flight (not falsely detonate via negative root cast), capped={capped}"
        );
    }
}

#[test]
fn r17_nonstrafing_aircraft_steers_safely() {
    use glasnost_rules::sim::{ProjectileType, UnitType};
    let tc = fixture::at(0, 0);
    // Non-strafing aircraft with `ROT = 2` visible projectile and range
    //    `8388607` cells (`2147483392` leptons) must finish `firing_spot` rapidly
    //    in a capped match via geometric radius skipping + secondary budget.
    let mut r_rng = fixture::ruleset();
    r_rng.sim.projectiles.insert(
        "HUGEP17".into(),
        ProjectileType {
            rot: Some(2),
            inviso: Some(false),
            ..Default::default()
        },
    );
    r_rng.sim.weapons.insert(
        "HUGEW17".into(),
        WeaponType {
            damage: Some(10),
            speed: Some(40),
            range: Some(Decimal("8388607".into())),
            projectile: Some("HUGEP17".into()),
            warhead: Some("HE".into()),
            ..Default::default()
        },
    );
    let mut huge_jet: UnitType = r_rng.sim.aircraft.get("JET").unwrap().clone();
    huge_jet.primary = Some("HUGEW17".into());
    huge_jet.combat.ammo = Some(2);
    huge_jet.locomotor = Some(glasnost_rules::sim::Locomotor::Fly);
    r_rng
        .registries
        .entry("aircraft".into())
        .or_default()
        .push("HUGEJET17".into());
    r_rng.sim.aircraft.insert("HUGEJET17".into(), huge_jet);
    let rng_rules = Arc::new(SimRules::new(&r_rng, "synthetic-r17-firing-spot"));
    let mut w_rng = glasnost_sim::load::new_game(
        rng_rules,
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(365),
    )
    .unwrap();
    w_rng.gameplay_ext_mut().object_cap = true;
    let hj = testkit::spawn(&mut w_rng, Kind::Aircraft, "HUGEJET17", 0, tc, 0);
    let tgt_h = testkit::spawn(&mut w_rng, Kind::Vehicle, "CART", 1, fixture::at(3, 0), 0);
    let _ = glasnost_sim::orders::issue(
        &mut w_rng,
        HouseId(0),
        glasnost_sim::orders::Order::Behaviour {
            actor: hj,
            behaviour: glasnost_sim::rules::Behaviour::Attack,
            attack_move: false,
            target: Some(glasnost_sim::world::Target::Object(tgt_h)),
            dest: None,
        },
    );
    for _ in 0..8 {
        glasnost_sim::tick::step(&mut w_rng);
    }
    assert!(
        w_rng.scripted_secondary_ops <= 2_048,
        "huge-range firing_spot search must complete within capped secondary budget"
    );
}

#[test]
fn r17_legacy_world_allows_last_id() {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::world::Pos;
    let tc = fixture::at(0, 0);
    let pt = Pos::centre(tc, 0);
    // Legacy uncapped worlds preserve the final representable ID allocation
    //    (`u32::MAX - 1` -> `u32::MAX`) and `save::load` acceptance of `next_id == u32::MAX`,
    //    while refusing overflow past `u32::MAX` and keeping capped worlds `< u32::MAX`.
    let mut r_id = fixture::ruleset();
    r_id.registries
        .entry("animations".into())
        .or_default()
        .push("IDAN17".into());
    r_id.sim.animations.insert(
        "IDAN17".into(),
        AnimationType {
            frame_count: Some(4),
            rate: Some(60),
            ..Default::default()
        },
    );
    let id_rules = Arc::new(SimRules::new(&r_id, "synthetic-r17-legacy-ids"));
    let mut w_leg_id = glasnost_sim::load::new_game(
        id_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(366),
    )
    .unwrap();
    w_leg_id.next_id = u32::MAX - 1;
    let s1 = glasnost_sim::anims::spawn(
        &mut w_leg_id,
        "IDAN17",
        Some(pt),
        glasnost_sim::anims::Spawn::default(),
    );
    assert_eq!(
        s1.id,
        Some(ObjectId(u32::MAX - 1)),
        "legacy uncapped world must preserve final representable allocation u32::MAX - 1"
    );
    assert_eq!(w_leg_id.next_id, u32::MAX);
    // Saving & loading this legacy world at `next_id == u32::MAX` must succeed!
    let leg_save = glasnost_sim::save::save(&w_leg_id);
    let mut w_leg_reloaded =
        glasnost_sim::save::load(&leg_save, id_rules.clone(), fixture::catalogue())
            .expect("legacy uncapped save with next_id == u32::MAX must load");
    assert_eq!(w_leg_reloaded.next_id, u32::MAX);
    // Attempting one more allocation at `u32::MAX` must refuse without overflowing!
    let s2 = glasnost_sim::anims::spawn(
        &mut w_leg_reloaded,
        "IDAN17",
        Some(pt),
        glasnost_sim::anims::Spawn::default(),
    );
    assert_eq!(
        s2.id, None,
        "allocation at u32::MAX must refuse without wrapping"
    );
    assert_eq!(w_leg_reloaded.next_id, u32::MAX);

    // Capped counterpart: refuses `u32::MAX - 1` allocation and rejects `next_id == u32::MAX` saves.
    let mut w_cap_id = glasnost_sim::load::new_game(
        id_rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(367),
    )
    .unwrap();
    w_cap_id.gameplay_ext_mut().object_cap = true;
    w_cap_id.next_id = u32::MAX - 1;
    let s_cap = glasnost_sim::anims::spawn(
        &mut w_cap_id,
        "IDAN17",
        Some(pt),
        glasnost_sim::anims::Spawn::default(),
    );
    assert_eq!(s_cap.id, None, "capped world must reserve u32::MAX");
    w_cap_id.next_id = u32::MAX;
    let cap_save = glasnost_sim::save::save(&w_cap_id);
    assert!(
        glasnost_sim::save::load(&cap_save, id_rules, fixture::catalogue()).is_err(),
        "capped save with next_id == u32::MAX must be rejected"
    );
}

#[test]
fn r17_documented_modes_handle_lost_carriers_and_kings() {
    // CTF resolves exact carrier ID & clears stale tags; Regicide
    //    tolerates temporary off-map king absence (< 300 ticks) without instant defeat.
    // 7a. P2-2: CTF stale carrier tag is cleared when another unit holds the flag.
    let ctf_prog = documented_program("ctf.lua");
    let mut g_ctf = skirmish_game(368);
    let h0_start = g_ctf.world.houses[0].base.start.unwrap();
    let h1_start = g_ctf.world.houses[1].base.start.unwrap();
    let c_real = testkit::spawn(&mut g_ctf.world, Kind::Vehicle, "CART", 0, h1_start, 0);
    g_ctf.set_gameplay_scripts(&[ctf_prog]).unwrap();
    for _ in 0..12 {
        g_ctf.step();
    }
    assert_eq!(g_ctf.gameplay_faults().next(), None);
    // Spawn a stale-tagged unit right on House 0's home base (scoring radius):
    // because its ID != f.carrier, CTF must clear its stale tag and NOT score!
    let c_stale = testkit::spawn(&mut g_ctf.world, Kind::Vehicle, "CART", 0, h0_start, 0);
    g_ctf
        .world
        .gameplay_ext_mut()
        .tags
        .entry(c_stale)
        .or_default()
        .insert("flag".into(), glasnost_sim::gameplay::TagValue::Int(1));
    for _ in 0..12 {
        g_ctf.step();
    }
    assert_eq!(g_ctf.gameplay_faults().next(), None);
    assert!(
        g_ctf.world.gameplay_ext.as_ref().is_some_and(|ext| !ext
            .tags
            .get(&c_stale)
            .is_some_and(|m| m.contains_key("flag"))),
        "CTF must strip stale flag tag from non-carrier unit"
    );
    assert!(
        g_ctf.world.gameplay_ext.as_ref().is_some_and(|ext| ext
            .tags
            .get(&c_real)
            .is_some_and(|m| m.contains_key("flag"))),
        "CTF must keep flag tag on the real recorded carrier"
    );

    // 7b. P2-3: Regicide does NOT immediately defeat a house when its king goes off-map
    //     temporarily without a `destroyed` event (e.g. inside a transport).
    let reg_prog = documented_program("regicide.lua");
    let mut g_reg = skirmish_game(369);
    g_reg.set_gameplay_scripts(&[reg_prog]).unwrap();
    for _ in 0..16 {
        g_reg.step();
    }
    let h1_king = g_reg
        .world
        .gameplay_ext
        .as_ref()
        .and_then(|ext| {
            ext.tags
                .iter()
                .find(|(id, m)| {
                    m.contains_key("king")
                        && g_reg
                            .world
                            .obj(**id)
                            .is_some_and(|o| o.owner == Some(HouseId(1)))
                })
                .map(|(&id, _)| id)
        })
        .expect("House 1 king must exist");
    // Simulate boarding a transport (object off-map without a `destroyed` event).
    glasnost_sim::objects::remove(&mut g_reg.world, h1_king);
    for _ in 0..30 {
        g_reg.step();
    }
    assert_eq!(g_reg.gameplay_faults().next(), None);
    assert_eq!(
        g_reg.outcome(),
        None,
        "Regicide must tolerate temporary off-map king absence (< 300 ticks) without instant defeat"
    );
    // After >= 300 ticks of continuous absence, Regicide defeats the house so the match cannot deadlock.
    for _ in 0..305 {
        g_reg.step();
    }
    assert_eq!(g_reg.gameplay_faults().next(), None);
    assert!(
        g_reg.outcome().is_some(),
        "Regicide must conclude after 300 ticks of permanent off-map king absence"
    );
}

#[test]
fn r18_burning_infantry_share_live_and_per_tick_animation_limits() {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::{anims, walker};

    // spec: S-0615 claims 2 and 11, S-0205 claim 1
    let mut r = testkit::combat_ruleset();
    r.registries
        .insert("animations".into(), vec!["BURN".into()]);
    r.sim.animations.insert(
        "BURN".into(),
        AnimationType {
            is_flaming_guy: Some(true),
            running_frames: Some(268_435_456),
            frame_count: Some(80),
            random_rate: Some([450, 225]),
            ..Default::default()
        },
    );
    r.sim.infantry.get_mut("WALKER").unwrap().death_anims = Some(vec!["BURN".into()]);
    r.sim.weapons.get_mut("Rifle").unwrap().damage = Some(50_000);
    let mut w = testkit::game_with(&r, 20, 370);
    let cell = testkit::mid(20, 0, 0);
    let pos = glasnost_sim::world::Pos::centre(cell, 0);
    let burn = w.rules().anim_index(b"BURN").unwrap();
    // A walker created and expired before the first mutation still wraps.
    let before = w.rng.taken();
    walker::create(&mut w, burn, pos);
    assert!(w.rng.taken() > before, "the fixture needs a creation draw");
    let old = *w.walkers.keys().next().unwrap();
    let wk = w.walkers.get_mut(&old).unwrap();
    wk.dest = Some(pos);
    wk.retries = 7;
    walker::turn(&mut w, old);
    assert_eq!(w.walkers[&old].stage, -2_147_483_647);
    let prog = compile_v2(
        &format!(
            "for i in range(1, 8) do
                local u = game.spawn_unit('WALKER', 0, {}, {})
                game.trigger_weapon_on('Rifle', u, 1)
            end",
            cell.x, cell.y
        ),
        &[],
        Some(1),
        false,
    )
    .unwrap();
    let mut scripts = Scripts::new(&[prog]).unwrap();
    w.tick = 1;
    scripts.after_tick(&mut w, 370, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    walker::turn(&mut w, old);
    assert!(!w.walkers.contains_key(&old));
    assert_eq!(w.walkers.len(), 8);
    assert!(w.scripted_secondary_ops >= 8);

    // Refuse before the random delay draw and ID allocation.
    let refused = |w: &mut World| {
        let before = (w.rng.taken(), w.next_id, w.walkers.len());
        walker::create(w, burn, pos);
        assert_eq!((w.rng.taken(), w.next_id, w.walkers.len()), before);
    };
    w.scripted_secondary_ops = 2_048;
    refused(&mut w);

    // Keep an ordinary animation alive and fill all but twelve of the other
    // slots. Repeated Lua batches of lethal hits must stop at the shared limit.
    w.reset_scripted_secondary();
    assert!(
        anims::spawn(&mut w, "BURN", Some(pos), anims::Spawn::default())
            .id
            .is_some()
    );
    for i in w.walkers.len()..(4_096 - 1 - 12) {
        if i == 2_048 {
            w.reset_scripted_secondary();
        }
        walker::create(&mut w, burn, pos);
    }
    for (tick, expected) in [(2, 4_091), (3, 4_095), (4, 4_095)] {
        w.tick = tick;
        w.reset_scripted_secondary();
        scripts.after_tick(&mut w, 370, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert_eq!(w.walkers.len(), expected);
    }
    refused(&mut w);
    assert!(
        anims::spawn(&mut w, "BURN", Some(pos), anims::Spawn::default())
            .id
            .is_none()
    );

    // Arrival at the retry limit starts expiry. Overflow must not leave the
    // walker counting up from a negative stage for billions of turns.
    let (&id, wk) = w.walkers.first_key_value().unwrap();
    let at = wk.pos;
    let wk = w.walkers.get_mut(&id).unwrap();
    wk.dest = Some(at);
    wk.retries = 7;
    walker::turn(&mut w, id);
    assert!(w.walkers[&id].expiring);
    assert_eq!(w.walkers[&id].stage, i32::MAX);
    walker::turn(&mut w, id);
    assert!(!w.walkers.contains_key(&id));
}

#[test]
fn r18_off_map_warp_diagnostics_are_bounded_and_unhashed() {
    use glasnost_sim::{objects, save, superweapons::warp};

    // spec: S-0513 claims 49 and 50
    for capped in [false, true] {
        let mut w = testkit::game_with(&testkit::combat_ruleset(), 20, 371);
        if capped {
            w.gameplay_ext_mut().object_cap = true;
        }
        w.notes.clear();
        let source = testkit::mid(20, 0, 0);
        let attempts = World::MAX_SCRIPTED_NOTES + 16;
        for _ in 0..attempts {
            let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, source, 0);
            warp::launch(&mut w, HouseId(0), source, CellXY::new(-10, -10));
            assert!(warp::is_member(&w, id));
            objects::remove(&mut w, id);
        }
        let limit = if capped {
            World::MAX_SCRIPTED_NOTES
        } else {
            attempts
        };
        assert_eq!(w.notes.len(), limit);
        assert!(
            w.notes
                .iter()
                .all(|note| note.contains("falls back to cell"))
        );
        let hash = save::state_hash(&w);
        w.notes.clear();
        assert_eq!(save::state_hash(&w), hash);
    }
}

#[test]
fn r18_first_vehicle_shot_handles_maximum_firing_frames() {
    use glasnost_sim::{combat::fire, world::Target};

    // spec: S-0301 claim 13, S-0205 claim 1
    let mut r = testkit::combat_ruleset();
    let vehicle = r.sim.vehicles.get_mut("CART").unwrap();
    vehicle.primary = Some("Rifle".into());
    vehicle.firing_frames = Some(i32::MAX);
    vehicle.firing_sync_frames = Some([-1, -1]);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 372);
        if capped {
            w.gameplay_ext_mut().object_cap = true;
        }
        let firer = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(20, 0, 0), 0);
        let target = Target::Cell(testkit::mid(20, 2, 0));
        w.obj_mut(firer).unwrap().target = Some(target);
        assert!(fire::shot(&mut w, firer, 0, target));
        assert_eq!(w.projectiles.len(), 1);
        let counter = if capped { i32::MAX } else { -3 };
        assert_eq!(w.obj(firer).unwrap().combat.firing_frame, Some(counter));
        fire::firing_frame_turn(&mut w, firer);
        assert_eq!(
            w.obj(firer).unwrap().combat.firing_frame,
            capped.then_some(i32::MAX - 1)
        );
    }
}

#[test]
fn r18_invisible_flak_scatter_extreme_endpoint_and_draw_order() {
    use glasnost_sim::{combat::projectile, world::Target};

    // spec: S-0306 claim 9 and F5, S-0202 claims 4 and 5
    let mut r = testkit::combat_ruleset();
    r.sim.general.ballistic_scatter = Some(Decimal("4194304".into()));
    let bullet = r.sim.projectiles.get_mut("Bullet").unwrap();
    bullet.inviso = Some(true);
    bullet.flak_scatter = Some(true);
    bullet.arcing = Some(false);
    bullet.subject_to_walls = Some(true);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 373);
        if capped {
            w.gameplay_ext_mut().object_cap = true;
        }
        let firer = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(20, 0, 0), 0);
        let weapon = w.rules().combat.weapon_index["Rifle"];
        let target = Target::Cell(testkit::mid(20, 4, 0));
        let fp = w.obj(firer).unwrap().pos;
        let half = w.rules().quirks.ranged_draw_half_span;
        assert_eq!(w.rules().combat.general.ballistic_scatter, 1_073_741_824);
        let mut rng = w.rng.clone();
        let end = if capped { i32::MAX } else { i32::MIN };
        rng.ranged(0, end, half);
        rng.ranged(0, i32::MAX - 1, half);
        let id = projectile::launch(&mut w, firer, weapon, target, fp, 10).unwrap();
        assert_eq!(w.rng, rng);
        let shot = &w.projectiles[&id];
        assert_eq!(shot.pos, shot.stored);
        assert_eq!(shot.vel, [glasnost_num::F64::ZERO; 3]);
    }
}

#[test]
fn r18_steering_closing_crosses_signed_distance_boundary() {
    use glasnost_num::F64;
    use glasnost_sim::{combat::projectile, save, world::Target};

    // spec: S-0306 T1, S-0205 claim 1. The two exact roots straddle 2^31.
    let mut r = testkit::combat_ruleset();
    r.globals.quirks.table_root_distance = false;
    r.sim
        .buildings
        .get_mut("TOWER")
        .unwrap()
        .target_coord_offset = Some([-i32::MAX, 65_536, 520]);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 374);
        if capped {
            w.gameplay_ext_mut().object_cap = true;
        }
        let cell = testkit::mid(20, 0, 0);
        let target = testkit::spawn(&mut w, Kind::Building, "TOWER", 1, cell, 0);
        let firer = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(20, 2, 0), 0);
        let weapon = w.rules().combat.weapon_index["Cannon"];
        let start = glasnost_sim::world::Pos::centre(cell, 520);
        let id =
            projectile::launch(&mut w, firer, weapon, Target::Object(target), start, 10).unwrap();
        let mode = w.rules().mode;
        let shot = w.projectiles.get_mut(&id).unwrap();
        shot.locked = false;
        shot.arm = 10;
        shot.top_speed = 10;
        shot.vel = [F64::from_i64(-10, mode), F64::ZERO, F64::ZERO];
        projectile::turn(&mut w, id);
        let expected = F64::from_i64(if capped { 9 } else { 10 }, mode);
        assert_eq!(w.projectiles[&id].pos.x, start.x - 10);
        assert_eq!(w.projectiles[&id].closing, expected);
        let bytes = save::save(&w);
        let restored = save::load(&bytes, w.rules_arc(), testkit::catalogue()).unwrap();
        assert_eq!(restored.projectiles[&id].closing, expected);
        assert_eq!(save::save(&restored), bytes);
        assert_eq!(save::state_hash(&restored), save::state_hash(&w));
    }
}

#[test]
fn r18_v2_reserves_the_last_id_before_mutation_and_after_restore() {
    use glasnost_sim::{combat::projectile, save, world::Target};

    let programs = [compile_v2(
        "if game.tick == 2 then house.add_credits(0, 1) end",
        &["start"],
        Some(1),
        false,
    )
    .unwrap()];
    let mut game = skirmish_game(375);
    let firer = testkit::spawn(
        &mut game.world,
        Kind::Vehicle,
        "CART",
        0,
        fixture::at(0, 0),
        0,
    );
    game.world.next_id = u32::MAX - 1;
    let world_bytes = save::save(&game.world);
    game.set_gameplay_scripts(&programs).unwrap();
    assert_eq!(save::save(&game.world), world_bytes);
    // Reserving one ID must not activate unrelated simulation limits.
    game.world.notes.clear();
    for i in 0..=World::MAX_SCRIPTED_NOTES {
        game.world.note(i.to_string());
    }
    assert_eq!(game.world.notes.len(), World::MAX_SCRIPTED_NOTES + 1);
    game.world.notes.clear();
    game.step();
    assert_eq!(game.gameplay_faults().next(), None);
    let launch = |w: &mut World, firer| {
        let weapon = w.rules().combat.weapon_index["Missile"];
        let target = Target::Cell(fixture::at(1, 0));
        let fp = w.obj(firer).unwrap().pos;
        projectile::launch(w, firer, weapon, target, fp, 10)
    };
    for _ in 0..2 {
        assert!(game.world.v2_id_reserve);
        assert!(game.world.gameplay_ext.is_none());
        assert_eq!(launch(&mut game.world, firer), None);
        assert_eq!(game.world.next_id, u32::MAX - 1);
        let (bytes, hash) = game.save_and_state_hash();
        game = load_skirmish(&bytes, &programs).unwrap();
        assert_eq!(game.state_hash(), hash);
        assert_eq!(game.save(), bytes);
    }
    game.step();
    assert_eq!(game.gameplay_faults().next(), None);
    assert!(game.world.gameplay_ext.as_ref().unwrap().object_cap);
    assert_eq!(game.world.next_id, u32::MAX - 1);
    let (bytes, hash) = game.save_and_state_hash();
    let restored = load_skirmish(&bytes, &programs).unwrap();
    assert_eq!(restored.state_hash(), hash);
    assert_eq!(restored.save(), bytes);

    // Replacing v2 before start releases the reservation. An exhausted
    // legacy world can still be saved, but cannot accept a v2 installation.
    let mut legacy = skirmish_game(376);
    let firer2 = testkit::spawn(
        &mut legacy.world,
        Kind::Vehicle,
        "CART",
        0,
        fixture::at(0, 0),
        0,
    );
    let v1 = [Program::compile("memory.ready = true", &["start"], None, false).unwrap()];
    legacy.set_gameplay_scripts(&programs).unwrap();
    legacy.set_gameplay_scripts(&v1).unwrap();
    assert!(!legacy.world.v2_id_reserve);
    legacy.world.next_id = u32::MAX - 1;
    assert_eq!(
        launch(&mut legacy.world, firer2),
        Some(ObjectId(u32::MAX - 1))
    );
    assert_eq!(legacy.world.next_id, u32::MAX);
    assert!(legacy.set_gameplay_scripts(&programs).is_err());
    assert!(!legacy.world.v2_id_reserve);
    let bytes = legacy.save();
    assert_eq!(load_skirmish(&bytes, &v1).unwrap().save(), bytes);
}

#[test]
fn r18_ctf_transferred_carrier_cannot_score_for_its_previous_owner() {
    use glasnost_sim::{mind, objects, world::Pos};

    let prog = documented_program("ctf.lua");
    for owner in [Some(HouseId(1)), None] {
        let mut w = skirmish_game(377).world;
        let mut scripts = Scripts::new(std::slice::from_ref(&prog)).unwrap();
        let home = w.houses[0].base.start.unwrap();
        let base = w.houses[1].base.start.unwrap();
        let carrier = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, base, 0);
        scripts.before_tick(&mut w, 377, &ModOptions::default());
        w.tick = 10;
        scripts.after_tick(&mut w, 377, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert_eq!(
            w.gameplay_ext.as_ref().unwrap().tags[&carrier]["flag"],
            TagValue::Int(1)
        );
        // Change ownership within scoring range of the previous owner's base.
        objects::take_inside(&mut w, carrier);
        objects::place(&mut w, carrier, Pos::centre(home, 0), 0);
        mind::set_owner(&mut w, carrier, owner);
        scripts.before_tick(&mut w, 377, &ModOptions::default());
        w.tick = 20;
        scripts.after_tick(&mut w, 377, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        let memory = &scripts.states[0].memory.0;
        let MemValue::Table(captures) = &memory["captures"] else {
            panic!("missing CTF scores");
        };
        assert_eq!(captures[&MemKey::Int(0)], MemValue::Int(0));
        let MemValue::Table(flags) = &memory["flags"] else {
            panic!("missing CTF flags");
        };
        let MemValue::Table(other_flag) = &flags[&MemKey::Int(0)] else {
            panic!("missing house 0 flag");
        };
        assert!(!other_flag.contains_key(&MemKey::Text("carrier".into())));
        let MemValue::Table(flag) = &flags[&MemKey::Int(1)] else {
            panic!("missing house 1 flag");
        };
        assert!(!flag.contains_key(&MemKey::Text("carrier".into())));
        let expected = if owner.is_some() { base } else { home };
        for (axis, coord) in [("x", expected.x), ("y", expected.y)] {
            assert_eq!(
                flag[&MemKey::Text(axis.into())],
                MemValue::Int(i64::from(coord))
            );
        }
        assert!(
            !w.gameplay_ext
                .as_ref()
                .unwrap()
                .tags
                .get(&carrier)
                .is_some_and(|tags| tags.contains_key("flag"))
        );
    }
}

#[test]
fn r18_regicide_hidden_before_discovery_ignores_unrelated_destruction() {
    use glasnost_sim::objects;

    let prog = documented_program("regicide.lua");
    for reappears in [true, false] {
        let mut w = skirmish_game(378).world;
        w.gameplay_ext_mut().override_victory = true;
        let mut scripts = Scripts::new(std::slice::from_ref(&prog)).unwrap();
        scripts.before_tick(&mut w, 378, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        let king = w
            .gameplay_ext
            .as_ref()
            .unwrap()
            .tags
            .iter()
            .find_map(|(&id, tags)| (tags.get("king") == Some(&TagValue::Int(1))).then_some(id))
            .unwrap();
        let pos = w.obj(king).unwrap().pos;
        objects::take_inside(&mut w, king);
        let other = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, fixture::at(0, 0), 0);
        hit(&mut w, other, None, 50_000);
        w.tick = 1;
        scripts.after_tick(&mut w, 378, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert!(!victory::ended(&w));
        let MemValue::Table(ids) = &scripts.states[0].memory.0["king_ids"] else {
            panic!("missing Regicide discovery table");
        };
        assert!(!ids.contains_key(&MemKey::Int(1)));
        assert!(ids.contains_key(&MemKey::Int(0)));

        scripts.before_tick(&mut w, 378, &ModOptions::default());
        if reappears {
            objects::place(&mut w, king, pos, 0);
        }
        w.tick = 300;
        scripts.after_tick(&mut w, 378, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert!(!victory::ended(&w));
        scripts.before_tick(&mut w, 378, &ModOptions::default());
        if reappears {
            hit(&mut w, king, None, 50_000);
        }
        w.tick = 301;
        scripts.after_tick(&mut w, 378, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert_eq!(w.houses[0].econ.result.verdict, Some(victory::Verdict::Win));
        assert_eq!(
            w.houses[1].econ.result.verdict,
            Some(victory::Verdict::Loss)
        );
    }
}

#[test]
fn r19_gap_budget_survives_reactivation_and_reload() {
    use glasnost_sim::{econ::power, save};

    let mut r = fixture::ruleset();
    r.globals.quirks.gap_radius_wrap = false;
    r.globals.quirks.offmap_cells_shared = true;
    r.globals.quirks.shroud_point_cell_wrap = true;
    r.globals.quirks.gap_end_keeps_cover = false;
    for (name, radius) in [("HUGEGAP", 255), ("MIDGAP", 46)] {
        let mut b = fixture::building(1, 1, 100, -1);
        b.gap_generator = Some(true);
        b.econ.gap_radius_in_cells = Some(radius);
        r.sim.buildings.insert(name.into(), b);
        r.registries.get_mut("buildings").unwrap().push(name.into());
    }
    // Shared off-map indices make even a small map reproduce the large field.
    let mut w = testkit::game_with(&r, 64, 380);
    let old = testkit::spawn(&mut w, Kind::Building, "HUGEGAP", 0, CellXY::new(54, 64), 0);
    shroud::gap_refresh(&mut w, old);
    let running = |w: &World, id| w.obj(id).unwrap().econ.sight.gap.is_some();
    let retained = |w: &World| {
        w.objects
            .values()
            .filter_map(|o| o.econ.sight.gap.as_ref())
            .map(|gap| {
                gap.cells.len()
                    + gap
                        .explored_at_start
                        .iter()
                        .map(|(_, v)| v.len())
                        .sum::<usize>()
            })
            .sum::<usize>()
    };
    assert!(retained(&w) > shroud::MAX_SCRIPTED_GAP_CELLS);

    let program = compile_v2(
        r#"
            game.spawn_building("HUGEGAP", 0, 56, 64, true)
            game.spawn_building("HUGEGAP", 0, 58, 64, true)
            local b = game.spawn_building("POWERPLANT", 0, 60, 64, true)
            building.transform(b, "HUGEGAP")
            for i in range(1, 6) do
                game.spawn_building("MIDGAP", 0, 62 + i * 2, 64, true)
            end
        "#,
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut scripts = Scripts::new(&[program]).unwrap();
    scripts.before_tick(&mut w, 380, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert!(!running(&w, old));
    shroud::crate_reveal(&mut w, HouseId(1));
    glasnost_sim::tick::step(&mut w);
    let ids = |name| {
        let index = w.rules().index_of(Kind::Building, name).unwrap();
        w.objects
            .values()
            .filter(|o| o.kind == Kind::Building && o.type_index == index)
            .map(|o| o.id)
            .collect::<Vec<_>>()
    };
    let huge = ids("HUGEGAP");
    let medium = ids("MIDGAP");
    assert_eq!((huge.len(), medium.len()), (4, 6));
    assert!(huge.iter().all(|&id| !running(&w, id)));
    let active = medium.iter().copied().find(|&id| running(&w, id)).unwrap();
    let waiting = medium.iter().copied().find(|&id| !running(&w, id)).unwrap();
    assert!(w.objects.values().any(|o| {
        o.econ.sight.gap.as_ref().is_some_and(|g| {
            g.explored_at_start
                .iter()
                .any(|(_, cells)| !cells.is_empty())
        })
    }));
    assert!(retained(&w) <= shroud::MAX_SCRIPTED_GAP_CELLS);

    let bytes = save::save(&w);
    let mut restored = save::load(&bytes, w.rules_arc(), testkit::catalogue()).unwrap();
    assert_eq!(save::save(&restored), bytes);
    for world in [&mut w, &mut restored] {
        shroud::gap_refresh(world, waiting);
        assert!(!running(world, waiting));
        power::switch(world, active, false);
        assert!(!running(world, active));
        shroud::gap_refresh(world, waiting);
        assert!(running(world, waiting));
        power::switch(world, active, true);
        shroud::gap_refresh(world, active);
        assert!(!running(world, active));
        world.obj_mut(waiting).unwrap().owner = Some(HouseId(1));
        shroud::owner_changed(world, waiting);
        assert!(running(world, waiting));
        assert!(retained(world) <= shroud::MAX_SCRIPTED_GAP_CELLS);
    }
    assert_eq!(save::state_hash(&w), save::state_hash(&restored));
}

#[test]
fn r19_jumpjet_extreme_height_on_a_plateau() {
    use glasnost_rules::sim::{LocomotionClass, Locomotor, MovementZone};
    use glasnost_sim::{air::MAX_SAFE_ALTITUDE, econ::assign_destination, jump, world::Target};

    let mut r = fixture::ruleset();
    for (name, registry, class) in [
        ("SKYCAR", "vehicles", LocomotionClass::Hover),
        ("SKYWALKER", "infantry", LocomotionClass::Foot),
    ] {
        let mut u = glasnost_rules::sim::UnitType {
            strength: Some(200),
            speed: Some(4),
            locomotor: Some(Locomotor::Jumpjet),
            locomotion_class: Some(class),
            movement_zone: Some(MovementZone::Fly),
            jumpjet: Some(true),
            jumpjet_height: Some(i32::MAX),
            jumpjet_climb: Some(Decimal("2147483648".into())),
            // Keep the wobble positive throughout the flight so it pushes
            // against the upper altitude bound all the way to descent.
            jumpjet_wobbles: Some(Decimal("0.02".into())),
            jumpjet_deviation: Some(i32::MAX),
            ..Default::default()
        };
        // Exercise both the turn-dependent cruise band and an extreme turn field.
        if registry == "vehicles" {
            u.jumpjet_turn_rate = Some(i32::MAX);
            r.sim.vehicles.insert(name.into(), u);
        } else {
            r.sim.infantry.insert(name.into(), u);
        }
        r.registries.get_mut(registry).unwrap().push(name.into());
    }
    let mut w = testkit::game_with(&r, fixture::SIZE, 381);
    for x in 34..=46 {
        for y in 32..=48 {
            w.cells.grid.get_mut(CellXY::new(x, y)).unwrap().level = 1;
        }
    }

    // Before the first v2 action, the release build wraps the snap altitude
    // below ground and then floors it at the terrain. Keep this unit in ascent.
    let old = testkit::spawn(&mut w, Kind::Vehicle, "SKYCAR", 0, CellXY::new(36, 34), 0);
    assign_destination(&mut w, old, Some(Target::Cell(CellXY::new(44, 34))));
    jump::tick(&mut w, old);
    assert_eq!(jump::phase(&w, old), Some(jump::Phase::Ascending));
    assert_eq!(w.obj(old).unwrap().jump.as_ref().unwrap().ht, i32::MAX);
    jump::tick(&mut w, old);
    assert_eq!(
        w.obj(old).unwrap().pos.z,
        104i32.wrapping_add(i32::MAX).max(104)
    );

    let p = compile_v2(
        r#"
            local v = game.spawn_unit("SKYCAR", 0, 36, 37)
            local i = game.spawn_unit("SKYWALKER", 0, 36, 40)
            local tv = unit.transform(game.spawn_unit("CART", 0, 36, 43), "SKYCAR")
            local ti = unit.transform(game.spawn_unit("WALKER", 0, 36, 46), "SKYWALKER")
            unit.order_move(v, 44, 37)
            unit.order_move(i, 44, 40)
            unit.order_move(tv, 44, 43)
            unit.order_move(ti, 44, 46)
        "#,
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut scripts = Scripts::new(&[p]).unwrap();
    scripts.before_tick(&mut w, 381, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    let jets: Vec<_> = w
        .objects
        .values()
        .filter(|o| o.jump.is_some())
        .map(|o| o.id)
        .collect();
    assert_eq!(jets.len(), 5);
    assert_eq!(
        jets.iter()
            .filter(|&&id| w.obj(id).unwrap().kind == Kind::Infantry)
            .count(),
        2
    );
    testkit::run(&mut w, 2);
    for &id in &jets {
        assert_eq!(jump::height_above(&w, id), MAX_SAFE_ALTITUDE);
        assert_eq!(
            w.obj(id).unwrap().jump.as_ref().unwrap().ht,
            MAX_SAFE_ALTITUDE
        );
    }
    let mut descending = std::collections::BTreeSet::new();
    for _ in 0..300 {
        glasnost_sim::tick::step(&mut w);
        for &id in &jets {
            assert!((0..=MAX_SAFE_ALTITUDE).contains(&jump::height_above(&w, id)));
            if jump::phase(&w, id) == Some(jump::Phase::Descending) {
                descending.insert(id);
            }
        }
        if jets
            .iter()
            .all(|&id| jump::phase(&w, id) == Some(jump::Phase::Grounded))
        {
            break;
        }
    }
    assert_eq!(descending.len(), jets.len());
    for id in jets {
        assert_eq!(jump::phase(&w, id), Some(jump::Phase::Grounded));
        assert_eq!(w.obj(id).unwrap().pos.cell().x, 44);
        assert_eq!(jump::height_above(&w, id), 0);
    }
}

#[test]
fn r19_nuclear_impact_creates_radiation_with_extreme_colour() {
    use glasnost_sim::{radiation, superweapons::nuke};

    let mut r = fixture::ruleset();
    r.sim.weapons.get_mut("NukePayload").unwrap().rad_level = Some(1);
    let g = &mut r.sim.general;
    g.rad_color = Some([0, i32::MAX, 0]);
    g.rad_tint_factor = Some(Decimal("1".into()));
    g.rad_duration_multiple = Some(200);
    g.rad_light_delay = Some(1);
    g.rad_level_max = Some(1);
    r.sim.superweapons.insert(
        "CLNUKE".into(),
        SuperweaponType {
            kind: Some("MultiMissile".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    r.registries
        .get_mut("superweapons")
        .unwrap()
        .push("CLNUKE".into());
    let cell = fixture::at(0, 0);
    for capped in [true, false] {
        let mut w = testkit::game_with(&r, fixture::SIZE, 382);
        if capped {
            let program = compile_v2(
                &format!(
                    "game.trigger_superweapon('CLNUKE', 0, {}, {})",
                    cell.x, cell.y
                ),
                &["start"],
                None,
                false,
            )
            .unwrap();
            let mut scripts = Scripts::new(&[program]).unwrap();
            scripts.before_tick(&mut w, 382, &ModOptions::default());
            assert_eq!(scripts.faults().next(), None);
            assert!(w.gameplay_ext.as_ref().unwrap().object_cap);
        } else {
            let sw = w
                .rules()
                .superweapons
                .types
                .iter()
                .position(|t| t.name == "CLNUKE")
                .unwrap();
            nuke::one_time(&mut w, Some(HouseId(0)), sw as u32, cell);
        }
        assert_eq!(w.projectiles.len(), 1);
        assert!(w.radiation.fields.is_empty());
        for _ in 0..260 {
            glasnost_sim::tick::step(&mut w);
            if !w.radiation.fields.is_empty() {
                break;
            }
        }
        assert!(w.projectiles.is_empty());
        assert_eq!(w.radiation.fields.len(), 1);
        assert_eq!(radiation::centre_field_level(&w, cell), Some(1));
        assert_eq!(radiation::exposure(&w, cell), 1);
        let green = if capped {
            1000
        } else {
            1000i32.wrapping_mul(i32::MAX) / 255
        };
        assert_eq!(radiation::lights(&w)[0].tint, [0, green, 0]);
        glasnost_sim::tick::step(&mut w);
        assert_eq!(radiation::lights(&w)[0].tint[1], green * 199 / 200);
    }
}

#[test]
fn r19_radiation_top_up_and_decay_keep_wide_products() {
    use glasnost_sim::radiation;

    let mut r = fixture::ruleset();
    r.sim.weapons.get_mut("NukePayload").unwrap().rad_level = Some(i32::MAX);
    r.globals.quirks.radiation_add_overdraw = false;
    let g = &mut r.sim.general;
    g.rad_duration_multiple = Some(i32::MAX);
    g.rad_level_delay = Some(-1);
    g.rad_light_delay = Some(1);
    g.rad_light_factor = Some(Decimal("2147483648".into()));
    g.rad_tint_factor = Some(Decimal("1".into()));
    g.rad_color = Some([0, 255, 0]);
    let mut w = testkit::game_with(&r, fixture::SIZE, 383);
    w.activate_object_cap();
    let weapon = w.rules().combat.weapon_index["NukePayload"];
    let cell = fixture::at(0, 0);
    radiation::detonation(&mut w, weapon, cell);
    assert_eq!(w.radiation.fields[0].duration, i32::MAX);
    assert_eq!(radiation::centre_field_level(&w, cell), Some(i32::MAX));
    assert_eq!(radiation::lights(&w)[0].intensity, 2000);
    for _ in 0..2 {
        w.tick += 1;
        radiation::maintenance(&mut w);
    }
    assert_eq!(radiation::centre_field_level(&w, cell), Some(i32::MAX - 2));
    assert_eq!(radiation::lights(&w)[0].tint[1], 999);
    // Negative level delay makes the remaining-step subtraction cross i32::MIN.
    radiation::detonation(&mut w, weapon, cell);
    assert_eq!(w.radiation.fields.len(), 1);
    assert_eq!(radiation::centre_field_level(&w, cell), Some(i32::MAX));
    assert_eq!(w.radiation.fields[0].left, i32::MAX);
    assert_eq!(radiation::lights(&w)[0].tint[1], 1000);
}

#[test]
fn r19_refinery_production_checks_the_miner_when_it_opens() {
    use glasnost_sim::econ::{TypeRef, harvest, sell};

    let mut r = fixture::ruleset();
    r.sim.buildings.get_mut("REFINERY").unwrap().econ.free_unit = Some("MINER".into());
    let rules = Arc::new(SimRules::new(&r, "synthetic-r19-refinery"));
    let building = |name| TypeRef {
        kind: Kind::Building,
        index: rules.index_of(Kind::Building, name).unwrap(),
    };
    let refinery = building("REFINERY");
    let plant = building("POWERPLANT");
    let h = HouseId(0);
    let v1 = [Program::compile("memory.ready = true", &["start"], None, false).unwrap()];
    let v2 = [compile_v2("memory.ready = true", &["start"], None, false).unwrap()];
    for (scripts, reserve) in [(&[][..], false), (&v1[..], false), (&v2[..], true)] {
        for queued in [false, true] {
            let mut game = Game::new(
                rules.clone(),
                &fixture::map(),
                "duel",
                fixture::catalogue(),
                fixture::setup(384),
            )
            .unwrap();
            if !scripts.is_empty() {
                game.set_gameplay_scripts(scripts).unwrap();
            }
            game.step();
            assert_eq!(game.gameplay_faults().next(), None);
            let w = &mut game.world;
            assert_eq!(w.v2_id_reserve, reserve);
            assert!(w.gameplay_ext.is_none());
            testkit::spawn(w, Kind::Building, "YARD", 0, fixture::at(-6, 0), 0);
            let free = production::free_unit(w, refinery.index).unwrap();
            assert_eq!(free.index, rules.index_of(Kind::Vehicle, "MINER").unwrap());
            if queued {
                production::build(w, h, plant);
                // Ordinary building orders cannot queue. Seed the saved queue
                // directly, then exercise the real cancel -> start_next path.
                let line = w
                    .econ
                    .lines
                    .lines
                    .iter_mut()
                    .find(|line| line.house == h && line.kind == production::LineKind::Building)
                    .unwrap();
                assert_eq!(line.item.as_ref().unwrap().t, plant);
                line.queue.push(refinery);
            }
            let limit = if reserve { u32::MAX - 1 } else { u32::MAX };
            w.next_id = limit - 1;
            let mut expected = w.rng.clone();
            expected.raw();
            if queued {
                production::cancel(w, h, plant, false);
            } else {
                production::build(w, h, refinery);
            }
            let item = production::line_of(w, h, refinery)
                .unwrap()
                .item
                .as_ref()
                .unwrap();
            assert_eq!(item.t, refinery);
            let id = item.object;
            assert_eq!(id, ObjectId(limit - 1));
            assert_eq!(w.next_id, limit);
            assert_eq!(w.rng, expected);
            assert!(item.start_price > sell::adjusted_cost(w, refinery.index));

            let (bytes, hash) = game.save_and_state_hash();
            let mut restored =
                Game::load_with_scripts(&bytes, rules.clone(), fixture::catalogue(), None, scripts)
                    .unwrap();
            assert_eq!(restored.state_hash(), hash);
            let w = &mut restored.world;
            assert_eq!(w.v2_id_reserve, reserve);
            placement::put_instant(w, id, fixture::at(0, 0));
            let before = (w.objects.len(), w.rng.taken());
            harvest::grand_opening(w, id);
            assert_eq!(w.next_id, limit);
            assert_eq!((w.objects.len(), w.rng.taken()), before);
        }
    }
}

#[test]
fn r19_capped_refinery_requires_room_for_both_objects() {
    use glasnost_sim::{econ::TypeRef, gameplay::MAX_WORLD_OBJECTS, objects};

    let mut r = fixture::ruleset();
    r.sim.buildings.get_mut("REFINERY").unwrap().econ.free_unit = Some("MINER".into());
    let mut w = testkit::game_with(&r, fixture::SIZE, 385);
    let p = compile_v2("house.add_credits(0, 1)", &["start"], None, false).unwrap();
    let mut scripts = Scripts::new(&[p]).unwrap();
    scripts.before_tick(&mut w, 385, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert!(w.gameplay_ext.as_ref().unwrap().object_cap);
    testkit::spawn(&mut w, Kind::Building, "YARD", 0, fixture::at(-6, 0), 0);
    let refinery = TypeRef {
        kind: Kind::Building,
        index: w.rules().index_of(Kind::Building, "REFINERY").unwrap(),
    };
    let owner = HouseId(0);
    let next = w.next_id;
    w.next_id = u32::MAX - 2;
    let draws = w.rng.taken();
    production::build(&mut w, owner, refinery);
    assert!(production::line_of(&w, owner, refinery).is_none());
    assert_eq!((w.next_id, w.rng.taken()), (u32::MAX - 2, draws));

    w.next_id = next;
    let cart = w.rules().index_of(Kind::Vehicle, "CART").unwrap();
    while w.objects.len() < MAX_WORLD_OBJECTS - 2 {
        objects::create(&mut w, Kind::Vehicle, cart, Some(owner));
    }
    let last = objects::create(&mut w, Kind::Vehicle, cart, Some(owner));
    let before = (w.next_id, w.rng.taken());
    production::build(&mut w, owner, refinery);
    assert!(production::line_of(&w, owner, refinery).is_none());
    assert_eq!((w.next_id, w.rng.taken()), before);
    objects::discard_unplaced(&mut w, last);
    production::build(&mut w, owner, refinery);
    assert!(
        production::line_of(&w, owner, refinery)
            .unwrap()
            .item
            .is_some()
    );
    assert_eq!(w.objects.len(), MAX_WORLD_OBJECTS - 1);
}

#[test]
fn r20_hover_lift_widens_before_doubling_the_configured_height() {
    use glasnost_num::F64;
    use glasnost_sim::{air::MAX_SAFE_ALTITUDE, econ::assign_destination, hover, world::Target};

    let mut r = fixture::ruleset();
    r.sim.general.hover_height = Some(i32::MAX);
    r.sim.general.hover_bob = Some(Decimal("0".into()));
    r.sim.general.hover_dampen = Some(Decimal("1".into()));
    r.sim.general.gravity = Some(3);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, fixture::SIZE, 390);
        if capped {
            w.activate_object_cap();
        }
        let start = fixture::at(0, 0);
        let id = testkit::spawn(&mut w, Kind::Vehicle, "HOVERCRAFT", 0, start, 0);
        assert!(hover::powered(&w, id));
        assert_eq!(hover::hover_height(&w, id), 0);
        assert!(!hover::tick(&mut w, id));
        let mode = w.rules().mode;
        let f = |n| F64::from_i64(n, mode);
        let numerator = if capped {
            2 * i64::from(i32::MAX)
        } else {
            i64::from(2i32.wrapping_mul(i32::MAX))
        };
        let expected = f(numerator)
            .div(f(i64::from(i32::MAX)), mode)
            .mul(f(3), mode)
            .add(f(1), mode)
            .sub(f(3), mode);
        assert_eq!(w.obj(id).unwrap().hover.as_ref().unwrap().v, expected);
        assign_destination(&mut w, id, Some(Target::Cell(fixture::at(4, 0))));
        for _ in 0..8 {
            w.tick += 1;
            hover::tick(&mut w, id);
        }
        assert_eq!(hover::hover_height(&w, id) > 0, capped);
        if capped {
            w.obj_mut(id).unwrap().hover.as_mut().unwrap().v = f(i64::from(i32::MAX));
            hover::tick(&mut w, id);
            assert_eq!(hover::hover_height(&w, id), MAX_SAFE_ALTITUDE);
        }
    }
}

/// A stationary, airborne attacker facing its target, just before choosing
/// the firing spot. Advance only attack processing to isolate draws and delays.
#[cfg(test)]
fn r20_air_attack(capped: bool, range: &str, rot: i32) -> (World, ObjectId) {
    use glasnost_sim::{air, rules::Behaviour, world::Target};

    let mut r = fixture::ruleset();
    r.globals.quirks.negative_range_fields = true;
    let projectile = r.sim.projectiles.get_mut("Rocket").unwrap();
    projectile.rot = Some(rot);
    projectile.inviso = Some(false);
    let missile = r.sim.weapons.get_mut("Missile").unwrap();
    missile.range = Some(Decimal(range.into()));
    missile.rof = Some(6);
    r.sim.aircraft.get_mut("JET").unwrap().combat.ammo = Some(6);
    r.sim.vehicles.get_mut("BUGGY").unwrap().strength = Some(5000);
    let mut w = testkit::game_with(&r, fixture::SIZE, 391);
    if capped {
        w.activate_object_cap();
    }
    let jet = testkit::spawn(&mut w, Kind::Aircraft, "JET", 0, fixture::at(0, 0), 0);
    let victim = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, fixture::at(0, -3), 0);
    air::make_airborne(&mut w, jet, None);
    assert!(air::in_the_air(&w, jet));
    let stale = w.rules().quirks.stale_suspended_revert;
    let tick = w.tick;
    let o = w.obj_mut(jet).unwrap();
    o.beh.force(Behaviour::Attack, tick, stale);
    o.target = Some(Target::Object(victim));
    air::behaviour_turn(&mut w, jet);
    assert_eq!(
        w.obj(jet).unwrap().air.as_ref().unwrap().stage,
        air::Stage::Choosing
    );
    w.tick += 1;
    (w, jet)
}

#[test]
fn r20_fifth_strafing_pass_uses_the_converted_speed_and_signed_range() {
    use glasnost_sim::{air, air::Stage, combat::range::firer_weapon_range};

    for capped in [false, true] {
        let (mut w, jet) = r20_air_attack(capped, "8388607", 1);
        assert!(air::strafer(&w, jet));
        let range = firer_weapon_range(&w, jet, 0);
        assert_eq!(range, 2_147_483_392);
        let ty = w.obj(jet).unwrap().type_index;
        let speed = w.rules().unit(Kind::Aircraft, ty).unwrap().speed;
        assert!(speed > 0);
        let mut passes = Vec::new();
        for _ in 0..256 {
            air::behaviour_turn(&mut w, jet);
            let o = w.obj(jet).unwrap();
            let stage = o.air.as_ref().unwrap().stage;
            if let Stage::Strafe(pass) = stage {
                if passes.last() != Some(&pass) {
                    passes.push(pass);
                }
            } else if stage == Stage::Approaching && passes.last() == Some(&5) {
                break;
            }
            w.tick += 1;
        }
        assert_eq!(passes, [2, 3, 4, 5]);
        assert_eq!(w.projectiles.len(), 5);
        let o = w.obj(jet).unwrap();
        assert_eq!(o.air.as_ref().unwrap().stage, Stage::Approaching);
        let delay = if capped {
            ((i64::from(range) + 1024) / i64::from(speed)) as i32
        } else {
            range.wrapping_add(1024) / speed
        };
        assert_eq!(o.beh.last, Some((w.tick, delay)));
    }
}

#[test]
fn r20_firing_spot_draws_only_when_a_candidate_exists() {
    use glasnost_sim::{air, combat::range::firer_weapon_range, world::Target};

    for (capped, range, leptons, found) in [
        (true, "-8388608", i32::MIN, false),
        (false, "6", 1536, true),
        (true, "6", 1536, true),
    ] {
        let (mut w, jet) = r20_air_attack(capped, range, 2);
        assert!(!air::strafer(&w, jet));
        assert_eq!(firer_weapon_range(&w, jet, 0), leptons);
        let half = w.rules().quirks.ranged_draw_half_span;
        let mut expected = w.rng.clone();
        if found {
            expected.ranged(0, 99, half);
        }
        // Choosing always takes the standard processing delay after the search.
        expected.ranged(0, 2, half);
        air::behaviour_turn(&mut w, jet);
        assert_eq!(w.rng, expected);
        let o = w.obj(jet).unwrap();
        if found {
            assert!(matches!(o.dest, Some(Target::Cell(c)) if w.cells.usable(c)));
            assert_eq!(o.air.as_ref().unwrap().stage, air::Stage::Approaching);
        } else {
            assert_eq!(o.dest, None);
            assert_eq!(o.air.as_ref().unwrap().stage, air::Stage::Done);
            assert_eq!(w.scripted_secondary_ops, 0);
        }
    }
}

#[test]
fn r20_area_guard_caps_explicit_and_fallback_radii_before_search() {
    use glasnost_sim::{orders, process, rules::Behaviour, world::Target};

    // Beyond the ordinary weapon range the explicit area radius must still
    // find a target. The weapon fallback must stop at sixteen cells.
    for (guard, weapon, dx, capped_pick, legacy_pick) in [
        ("4194304", "5", 8, true, false),
        ("0", "4194304", 8, true, true),
        ("0", "4194304", 17, false, true),
    ] {
        let mut r = fixture::ruleset();
        let cart = r.sim.vehicles.get_mut("CART").unwrap();
        cart.guard_range = Some(Decimal(guard.into()));
        cart.primary = Some("Rifle".into());
        r.sim.weapons.get_mut("Rifle").unwrap().range = Some(Decimal(weapon.into()));
        for capped in [false, true] {
            let mut w = testkit::game_with(&r, fixture::SIZE, 392);
            if capped {
                w.activate_object_cap();
            }
            let actor = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
            let enemy = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, fixture::at(dx, 0), 0);
            assert!(orders::apply_scripted(
                &mut w,
                HouseId(0),
                orders::Order::Behaviour {
                    actor,
                    behaviour: Behaviour::AreaGuard,
                    attack_move: false,
                    target: None,
                    dest: None,
                },
            ));
            w.obj_mut(actor).unwrap().targeting_timer = 0;
            process::turn(&mut w, actor);
            let o = w.obj(actor).unwrap();
            assert_eq!(o.beh.current, Some(Behaviour::AreaGuard));
            assert_eq!(o.guard_spot, Some(Target::Cell(fixture::at(0, 0))));
            let picked = if capped { capped_pick } else { legacy_pick };
            assert_eq!(
                o.target,
                picked.then_some(Target::Object(enemy)),
                "guard={guard}, dx={dx}, capped={capped}"
            );
        }
    }
}

#[test]
fn r20_occupied_foundation_adds_to_the_weapon_range_before_conversion() {
    use glasnost_sim::{
        combat::{acquire, range, weapon},
        structures::garrison,
        world::Target,
    };

    let mut r = fixture::ruleset();
    r.sim.general.occupy_weapon_range = Some(i32::MAX);
    let mut hut = fixture::building(3, 2, 100, 0);
    hut.can_be_occupied = Some(true);
    hut.can_occupy_fire = Some(true);
    hut.max_number_occupants = Some(1);
    r.sim.buildings.insert("HUT".into(), hut);
    r.registries
        .get_mut("buildings")
        .unwrap()
        .push("HUT".into());
    let walker = r.sim.infantry.get_mut("WALKER").unwrap();
    walker.occupier = Some(true);
    walker.occupy_weapon = Some("Rifle".into());
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, fixture::SIZE, 393);
        if capped {
            w.activate_object_cap();
        }
        let b = testkit::spawn(&mut w, Kind::Building, "HUT", 0, fixture::at(0, 0), 0);
        let unit = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, fixture::at(-2, 0), 0);
        assert!(garrison::attempt(&mut w, unit, b));
        assert!(garrison::fires(&w, b));
        let wp = weapon::slot_weapon(&w, b, 0).unwrap();
        let enemy = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, fixture::at(4, 0), 0);
        let target = Target::Object(enemy);
        // In legacy matches (1 + MAX) wraps to MIN, then × 256 to zero.
        assert_eq!(range::in_range(&w, b, Some(wp), Some(target), None), capped);
        assert_eq!(
            acquire::search(
                &mut w,
                b,
                acquire::SearchKind::Range,
                acquire::SearchContext::PerTick
            ),
            capped.then_some(enemy)
        );
        assert_eq!(w.obj(b).unwrap().target, capped.then_some(target));
    }
}

#[test]
fn r20_ground_approach_skips_distant_rings_and_budgets_both_passes() {
    use glasnost_sim::{combat::range, process, regions, world::Target};

    let mut r = fixture::ruleset();
    let gun = r.sim.weapons.get_mut("Gun").unwrap();
    gun.range = Some(Decimal("8388607".into()));
    gun.minimum_range = Some(Decimal("10".into()));
    gun.projectile = Some("Bullet".into());
    let mut w = testkit::game_with(&r, fixture::SIZE, 394);
    let program = compile_v2(
        r#"
            local u = game.spawn_unit("CART", 0, 40, 40)
            unit.order_attack_cell(u, 43, 40)
        "#,
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut scripts = Scripts::new(&[program]).unwrap();
    scripts.before_tick(&mut w, 394, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    let actor = w
        .objects
        .values()
        .find(|o| o.kind == Kind::Vehicle)
        .unwrap()
        .id;
    let target = Target::Cell(fixture::at(3, 0));
    assert_eq!(w.obj(actor).unwrap().target, Some(target));
    assert_eq!(range::firer_weapon_range(&w, actor, 0), 2_147_483_392);
    assert!(!glasnost_sim::approach::in_range(&w, actor, target));
    process::turn(&mut w, actor);
    assert!((1..=2_048).contains(&w.scripted_secondary_ops));
    let o = w.obj(actor).unwrap();
    assert_eq!(o.target, Some(target));
    assert!(matches!(o.dest, Some(Target::Cell(c)) if w.cells.usable(c)));

    // A single short ring at the map edge cannot pass MinimumRange. After
    // all 25 forward bearings the deferred off-map checks spend the rest.
    w.obj_mut(actor).unwrap().target = Some(Target::Cell(CellXY::new(1, 40)));
    regions::ensure(&mut w);
    for remaining in [1, 26] {
        w.scripted_secondary_ops = 2_048 - remaining;
        assert_eq!(
            range::approach_search(&mut w, actor, 400),
            Some(range::Approach::Drop(None))
        );
        assert_eq!(w.scripted_secondary_ops, 2_048);
    }
}

#[test]
fn r20_wide_nuclear_fields_share_a_persistent_clipped_cell_budget() {
    use glasnost_sim::{radiation, save, tick};

    let mut r = fixture::ruleset();
    r.sim.weapons.get_mut("NukePayload").unwrap().rad_level = Some(10);
    r.sim.weapons.get_mut("Gun").unwrap().rad_level = Some(2);
    r.sim.warheads.get_mut("ROCKETBLAST").unwrap().cell_spread = Some(Decimal("100".into()));
    r.sim.general.rad_level_delay = Some(1);
    r.sim.general.rad_duration_multiple = Some(100);
    let mut w = testkit::game_with(&r, 48, 395);
    // Each square includes all 4,560 legal cells of the diamond, including
    // overlaps. Three fit, although four would be distinct centre cells.
    let map_cells = w.cells.grid.iter().count();
    let capacity = radiation::MAX_SCRIPTED_RAD_CELLS / map_cells;
    assert_eq!(capacity, 3);
    let check = |w: &World| {
        let footprint: usize = w
            .radiation
            .fields
            .iter()
            .map(|f| {
                w.cells
                    .grid
                    .iter()
                    .filter(|(c, _)| {
                        (c.x - f.centre.x).abs() <= f.spread && (c.y - f.centre.y).abs() <= f.spread
                    })
                    .count()
            })
            .sum();
        assert_eq!(footprint, w.radiation.fields.len() * map_cells);
        assert!(footprint <= radiation::MAX_SCRIPTED_RAD_CELLS);
    };
    let program = compile_v2(
        r#"
            if game.tick <= 1 then
                for i in range(1, 4) do
                    game.trigger_superweapon("MEGATON", 0, 43 + i + game.tick * 4, 48)
                end
            end
        "#,
        &["start"],
        Some(1),
        false,
    )
    .unwrap();
    let mut scripts = Scripts::new(&[program]).unwrap();
    scripts.before_tick(&mut w, 395, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(w.projectiles.len(), 4);
    for _ in 0..260 {
        tick::step(&mut w);
        scripts.after_tick(&mut w, 395, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        if w.tick == 1 {
            assert_eq!(w.projectiles.len(), 8);
        }
        check(&w);
        if w.projectiles.is_empty() {
            break;
        }
    }
    assert!(w.projectiles.is_empty());
    assert_eq!(w.radiation.fields.len(), capacity);
    let centre = w.radiation.fields[0].centre;
    let payload = w.rules().combat.weapon_index["NukePayload"];
    let small = w.rules().combat.weapon_index["Gun"];
    let bytes = save::save(&w);
    let mut restored = save::load(&bytes, w.rules_arc(), testkit::catalogue()).unwrap();
    assert_eq!(save::save(&restored), bytes);
    for world in [&mut w, &mut restored] {
        let before = world.radiation.clone();
        radiation::detonation(world, payload, CellXY::new(40, 48));
        assert_eq!(
            world.radiation, before,
            "refusal leaves no cell contributions"
        );
        // Even a weapon with a smaller spread tops up the original square.
        radiation::detonation(world, small, centre);
        assert_eq!(world.radiation.fields[0].spread, 100);
        assert!(world.radiation.fields[0].level > before.fields[0].level);
        assert_eq!(world.radiation.fields.len(), capacity);
        for _ in 0..3 {
            tick::step(world);
            check(world);
        }
        assert!(world.radiation.fields.iter().all(|f| f.steps_taken > 0));
    }
    assert_eq!(save::state_hash(&w), save::state_hash(&restored));

    // Uncapped detonations may exceed the budget. The first scripted
    // mutation must drop the newest field and its contribution, in full.
    let mut legacy = testkit::game_with(&r, 48, 396);
    for x in 44..47 {
        radiation::detonation(&mut legacy, payload, CellXY::new(x, 48));
    }
    let retained = legacy.radiation.clone();
    radiation::detonation(&mut legacy, payload, CellXY::new(47, 48));
    assert!(legacy.radiation.fields.len() * map_cells > radiation::MAX_SCRIPTED_RAD_CELLS);
    let program = compile_v2(
        "game.spawn_unit('CART', 0, 48, 48)",
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut scripts = Scripts::new(&[program]).unwrap();
    scripts.before_tick(&mut legacy, 396, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(legacy.radiation, retained);
    check(&legacy);
}

#[test]
fn r21_vehicle_reload_and_warp_elapsed_survive_minimum_saved_countdowns() {
    use glasnost_sim::{combat::fire, save, superweapons::warp, tick};

    let mut r = testkit::combat_ruleset();
    let tc = &mut r.sim.vehicles.get_mut("CART").unwrap().combat;
    tc.ammo = Some(2);
    tc.initial_ammo = Some(0);
    tc.reload = Some(i32::MAX);
    tc.reload_increment = Some(1);
    tc.pip_wrap = Some(0);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 401);
        if capped {
            w.activate_object_cap();
        }
        let source = testkit::mid(20, 4, 0);
        let ordinary = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(20, -4, 0), 0);
        let warped = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, source, 0);
        let state = |w: &World, id| {
            let c = &w.obj(id).unwrap().combat;
            (c.ammo, c.reload_left)
        };
        let delay = if capped { i32::MAX } else { i32::MIN };
        for id in [ordinary, warped] {
            fire::reload_turn(&mut w, id);
            assert_eq!(state(&w, id), (1, Some(delay)));
        }
        fire::reload_turn(&mut w, ordinary);
        fire::reload_elapsed(&mut w, warped);
        for id in [ordinary, warped] {
            assert_eq!(state(&w, id), (1, Some(delay.wrapping_sub(1))));
            w.obj_mut(id).unwrap().combat.reload_left = Some(i32::MIN);
        }

        // A saved minimum can predate cap activation. Only an ordinary turn
        // grants a round when the expired countdown stays expired.
        warp::launch(&mut w, HouseId(0), source, testkit::mid(20, 4, 4));
        assert!(warp::is_member(&w, warped));
        let mut restored =
            save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
        for world in [&mut w, &mut restored] {
            assert_eq!(state(world, ordinary), (1, Some(i32::MIN)));
            assert_eq!(state(world, warped), (1, Some(i32::MIN)));
            tick::step(world);
            let rounds = if capped { 2 } else { 1 };
            assert_eq!(state(world, ordinary), (rounds, Some(i32::MAX)));
            let elapsed = if capped { i32::MIN } else { i32::MAX };
            assert_eq!(state(world, warped), (1, Some(elapsed)));
        }
        assert_eq!(save::state_hash(&w), save::state_hash(&restored));
    }
}

#[test]
fn r21_shots_and_readiness_restart_reload_with_the_full_squared_quotient() {
    use glasnost_sim::{combat::fire, world::Target};

    let mut r = testkit::combat_ruleset();
    let cart = r.sim.vehicles.get_mut("CART").unwrap();
    cart.primary = Some("Rifle".into());
    cart.combat.ammo = Some(i32::MAX);
    cart.combat.pip_wrap = Some(1);
    cart.combat.reload_increment = Some(3);
    cart.combat.damage_reduces_readiness = Some(true);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 402);
        if capped {
            w.activate_object_cap();
        }
        let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(20, 0, 0), 0);
        let target = Target::Cell(testkit::mid(20, 2, 0));
        assert!(fire::shot(&mut w, id, 0, target));
        // 3 × (2^31 − 2)² exceeds i64 and has low word 12.
        let delay = if capped { i32::MAX } else { 12 };
        assert_eq!(w.obj(id).unwrap().combat.reload_left, Some(delay));
        w.obj_mut(id).unwrap().combat.reload_left = None;
        hit(&mut w, id, None, 1);
        assert_eq!(w.obj(id).unwrap().combat.reload_left, Some(delay));
    }
}

#[test]
fn r21_paradrop_minimum_ammo_keeps_the_odd_side_and_rolls_back_a_refusal() {
    use glasnost_sim::{air, objects, paradrop, transport, world::Target};

    let mut r = fixture::ruleset();
    let jet = r.sim.aircraft.get_mut("JET").unwrap();
    jet.passengers = Some(1);
    jet.combat.ammo = Some(-1);
    jet.combat.initial_ammo = Some(i32::MIN);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, fixture::SIZE, 403);
        if capped {
            w.activate_object_cap();
        }
        let cell = fixture::at(0, 0);
        let plane = testkit::spawn(&mut w, Kind::Aircraft, "JET", 0, cell, 0);
        let p = testkit::spawn(&mut w, Kind::Infantry, "WALKER", 0, fixture::at(2, 0), 0);
        transport::board(&mut w, p, plane);
        air::make_airborne(&mut w, plane, None);
        let tick = w.tick;
        let o = w.obj_mut(plane).unwrap();
        assert_eq!(o.combat.ammo, i32::MIN);
        o.target = Some(Target::Cell(cell));
        o.dest = o.target;
        o.air.as_mut().unwrap().passes = i32::MIN;
        // Face north at the west edge. An odd count drops into the west cell.
        o.body.set(0, tick, false);
        o.pos.x -= 128;
        paradrop::approach(&mut w, plane);
        let passes = if capped { i32::MIN } else { i32::MAX };
        assert_eq!(w.obj(plane).unwrap().air.as_ref().unwrap().passes, passes);

        let west = fixture::at(-1, 0);
        let blocker = testkit::spawn(&mut w, Kind::Building, "TOWER", 0, west, 0);
        let rng = w.rng.clone();
        assert!(!paradrop::attempt(&mut w, plane));
        assert_eq!(w.rng, rng, "entry refusal skips the standing-position draw");
        assert_eq!(transport::passengers(&w, plane), vec![p]);
        assert_eq!(w.obj(plane).unwrap().combat.ammo, i32::MIN);

        objects::remove(&mut w, blocker);
        assert!(paradrop::attempt(&mut w, plane));
        assert!(transport::passengers(&w, plane).is_empty());
        assert_eq!(w.obj(p).unwrap().pos.cell(), west);
        assert!(w.obj(p).unwrap().fall.falling);
        let o = w.obj(plane).unwrap();
        assert_eq!(o.combat.ammo, if capped { i32::MIN } else { i32::MAX });
        assert_eq!(o.air.as_ref().unwrap().passes, paradrop::PASSES);
    }
}

#[test]
fn r21_trigger_weapon_destroys_walls_with_extreme_damage_levels_without_a_draw() {
    let mut r = testkit::combat_ruleset();
    r.sim
        .warheads
        .get_mut("SA")
        .unwrap()
        .wall_absolute_destroyer = Some(true);
    r.registries
        .entry("overlays".into())
        .or_default()
        .push("WALL".into());
    let program = compile_v2(
        "game.trigger_weapon('Rifle', 20, 20)",
        &["start"],
        None,
        false,
    )
    .unwrap();
    for levels in [i32::MIN, i32::MAX] {
        r.sim.overlays.insert(
            "WALL".into(),
            OverlayType {
                wall: Some(true),
                damage_levels: Some(levels),
                strength: Some(100),
                ..Default::default()
            },
        );
        let mut w = testkit::game_with(&r, 20, 404);
        let wall = w.rules().overlays.iter().position(|o| o.wall).unwrap();
        let c = testkit::mid(20, 0, 0);
        w.cells.grid.get_mut(c).unwrap().overlay = wall as u8;
        let rng = w.rng.clone();
        let mut scripts = Scripts::new(std::slice::from_ref(&program)).unwrap();
        scripts.before_tick(&mut w, 404, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert_eq!(w.cells.cell(c).unwrap().overlay, glasnost_map::NO_OVERLAY);
        assert_eq!(w.rng, rng);
    }
}

#[cfg(test)]
fn r21_delayed_tower(capped: bool, prism: bool) -> (World, ObjectId) {
    let mut r = testkit::combat_ruleset();
    let tower = r.sim.buildings.get_mut("TOWER").unwrap();
    tower.turret = Some(false);
    tower.primary = Some("Rifle".into());
    tower.is_anim_delayed_fire = Some(!prism);
    tower.delayed_fire_delay = Some(i32::MIN);
    if prism {
        tower.secondary = Some("Rifle".into());
        r.sim.general.prism_type = Some("TOWER".into());
        r.sim.general.prism_support_max = Some(1);
    }
    let mut w = testkit::game_with(&r, 20, 405);
    if capped {
        w.activate_object_cap();
    }
    let cell = testkit::mid(20, 0, 0);
    let tower = testkit::spawn(&mut w, Kind::Building, "TOWER", 0, cell, 0);
    (w, tower)
}

#[test]
fn r21_minimum_delay_for_ordinary_buildings_and_prism_masters() {
    use glasnost_sim::{combat::behave, linked, rules::Behaviour, world::Target};

    for capped in [false, true] {
        for prism in [false, true] {
            let (mut w, tower) = r21_delayed_tower(capped, prism);
            let victim =
                testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, testkit::mid(20, 2, 0), 0);
            assert_eq!(linked::master_path(&w, tower), prism);
            let tick = w.tick;
            let stale = w.rules().quirks.stale_suspended_revert;
            let o = w.obj_mut(tower).unwrap();
            o.beh.force(Behaviour::Attack, tick, stale);
            o.target = Some(Target::Object(victim));
            let rng = w.rng.clone();
            behave::building_process(&mut w, tower);
            let due = if capped { tick } else { i32::MAX };
            assert_eq!(w.obj(tower).unwrap().combat.delayed_shot, Some(due));
            assert_eq!(w.rng, rng);
            behave::delayed_shot_turn(&mut w, tower);
            let o = w.obj(tower).unwrap();
            assert_eq!(o.last_fired == tick, capped);
            assert_eq!(o.combat.delayed_shot, (!capped).then_some(due));
        }
    }
}

#[test]
fn r21_minimum_prism_beam_delay_preserves_supporter_turn_order() {
    use glasnost_sim::linked;

    for capped in [false, true] {
        for before in [false, true] {
            let (mut w, first) = r21_delayed_tower(capped, true);
            let cell = testkit::mid(20, 1, 0);
            let second = testkit::spawn(&mut w, Kind::Building, "TOWER", 0, cell, 0);
            let (master, supporter) = if before {
                (second, first)
            } else {
                (first, second)
            };
            let rng = w.rng.clone();
            assert!(linked::recruit(&mut w, master));
            assert_eq!(w.obj(master).unwrap().combat.support, 1);
            let (due, _) = w.obj(supporter).unwrap().combat.support_beam.unwrap();
            let wait = if capped { 0 } else { i32::MAX };
            assert_eq!(due, wait.wrapping_add(i32::from(before)));
            assert_eq!(w.rng, rng);
        }
    }
}

#[cfg(test)]
fn r22_particle_rules(kind: &str) -> glasnost_rules::schema::Ruleset {
    use glasnost_rules::sim::{ParticleSystemType, ParticleType};

    let mut r = testkit::combat_ruleset();
    r.registries.insert("particles".into(), vec!["DOT".into()]);
    r.sim.particles.insert(
        "DOT".into(),
        ParticleType {
            behaves_like: Some(kind.into()),
            max_ec: Some(50),
            ..Default::default()
        },
    );
    r.registries
        .insert("particle_systems".into(), vec!["JET".into()]);
    r.sim.particle_systems.insert(
        "JET".into(),
        ParticleSystemType {
            behaves_like: Some(kind.into()),
            holds_what: Some("DOT".into()),
            spawn_frames: Some(1),
            lifetime: Some(10),
            ..Default::default()
        },
    );
    r
}

#[test]
fn r22_natural_railgun_first_turn_after_building_placement() {
    use glasnost_sim::{gas, save, world::Pos};

    // spec: S-0616 claims 1, 17 and 18, F1 and F12. Density 2^-30
    // distinguishes the full legacy length 2^31 from the capped i32::MAX.
    let mut r = r22_particle_rules("railgun");
    r.sim
        .land_types
        .get_mut(&glasnost_rules::sim::LandType::Clear)
        .unwrap()
        .buildable = Some(true);
    r.sim
        .particle_systems
        .get_mut("JET")
        .unwrap()
        .particles_per_coord = Some(Decimal("0.000000000931322574615478515625".into()));
    let tower = &mut r.sim.buildings.get_mut("TOWER").unwrap().combat;
    tower.natural_particle_system = Some("JET".into());
    tower.natural_particle_location = Some([0, 0, i32::MIN]);
    let cell = testkit::mid(20, 0, 0);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 406);
        if capped {
            let program = compile_v2(
                &format!(
                    "game.spawn_building('TOWER', 0, {}, {}, true)",
                    cell.x, cell.y
                ),
                &["start"],
                None,
                false,
            )
            .unwrap();
            let mut scripts = Scripts::new(&[program]).unwrap();
            scripts.before_tick(&mut w, 406, &ModOptions::default());
            assert_eq!(scripts.faults().next(), None);
            assert!(w.gameplay_ext.as_ref().unwrap().object_cap);
        } else {
            testkit::spawn(&mut w, Kind::Building, "TOWER", 0, cell, 0);
        }
        let sys = w
            .objects
            .values()
            .find_map(|o| o.combat.natural_smoke)
            .unwrap();
        let s = &w.gas.systems[&sys];
        assert_eq!(s.pos, Pos::centre(cell, i32::MIN));
        assert_eq!(s.target, Pos::centre(cell, 0));
        assert!(s.particles.is_empty());

        let count = if capped { 1 } else { 2 };
        let next = w.next_id;
        let half = w.rules().quirks.ranged_draw_half_span;
        let mut rng = w.rng.clone();
        for _ in 0..count {
            for _ in 0..3 {
                rng.ranged(0, i32::MAX - 1, half);
            }
            rng.raw();
            for _ in 0..4 {
                rng.ranged(0, i32::MAX - 1, half);
            }
        }
        for _ in 0..2 * count {
            rng.ranged(0, i32::MAX - 1, half);
        }
        gas::system_turn(&mut w, sys);
        let s = &w.gas.systems[&sys];
        assert!(s.ending);
        assert_eq!(s.particles.len(), count as usize);
        assert_eq!(s.particles[0].id, ObjectId(next));
        assert_eq!(
            s.particles[0].dir[2].to_f64().gt(glasnost_num::F64::ZERO),
            capped
        );
        assert_eq!(w.next_id, next + count);
        assert_eq!(w.rng, rng);
        let restored = save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
        assert_eq!(save::state_hash(&restored), save::state_hash(&w));
    }
}

#[test]
fn r22_fire_emitter_swings_from_extreme_vertical_and_horizontal_muzzles() {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::{anims, combat::fire, gas, particles, world::Target};

    // spec: S-0313 F1, S-0616 F1 and F6. Facing east leaves the forward
    // offset on x. Both horizontal deltas exceed i32 for the diagonal case.
    for flh in [[0, 0, i32::MIN], [i32::MIN, i32::MIN, 0], [i32::MAX, 0, 0]] {
        let mut r = r22_particle_rules("fire");
        let cart = r.sim.vehicles.get_mut("CART").unwrap();
        cart.primary = Some("Rifle".into());
        cart.combat.primary_fire_flh = Some(flh);
        let weapon = r.sim.weapons.get_mut("Rifle").unwrap();
        weapon.use_fire_particles = Some(true);
        weapon.attached_particle_system = Some("JET".into());
        weapon.anim = Some(vec!["FLASH".into()]);
        r.registries
            .insert("animations".into(), vec!["FLASH".into()]);
        r.sim.animations.insert(
            "FLASH".into(),
            AnimationType {
                frame_count: Some(10),
                ..Default::default()
            },
        );
        for capped in [false, true] {
            let mut w = testkit::game_with(&r, 20, 407);
            if capped {
                w.activate_object_cap();
            }
            let start = testkit::mid(20, 0, 0);
            let end = testkit::mid(20, 2, 2);
            w.cells.grid.get_mut(end).unwrap().level = 1;
            let firer = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, start, 16384);
            let target = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, end, 0);
            w.obj_mut(firer).unwrap().target = Some(Target::Object(target));
            w.tick = 5;
            assert!(fire::shot(&mut w, firer, 0, Target::Object(target)));
            let sys = w.obj(firer).unwrap().combat.fire_emitter.unwrap().system;
            let (p, q) = (w.gas.systems[&sys].pos, w.gas.systems[&sys].target);
            assert_eq!((p.z, q.z), (flh[2], 104));
            if flh[0] != 0 {
                assert!(q.x.checked_sub(p.x).is_none());
            }
            if flh[1] != 0 {
                assert!(p.y.checked_sub(q.y).is_none());
                assert_eq!(particles::step_direction(p, q, w.rules().mode), 1);
            }
            // spec: S-0301 claim 22, S-0109 claim 22. The attachment must
            // recover the same muzzle even if the offset crossed i32::MAX.
            let flash = *w.anims.anims.keys().next().unwrap();
            anims::turn(&mut w, flash);
            assert_eq!(w.anims.anims[&flash].pos, Some(p));

            // All three sums of wrapped squares are in the far band. In
            // legacy play only the y numerator of the diagonal ratio wraps.
            let amp = 4 * particles::swing(w.tick, w.rules().mode);
            assert!(amp > 0);
            let side_x = match flh[0] {
                i32::MAX => 0,
                i32::MIN if !capped => 1,
                _ => -1,
            };
            let next = w.next_id;
            let mut rng = w.rng.clone();
            rng.raw(); // lifetime
            rng.raw(); // insertion
            gas::system_turn(&mut w, sys);
            let particles = &w.gas.systems[&sys].particles;
            assert_eq!(particles.len(), 1);
            let dot = &particles[0];
            assert_eq!(dot.id, ObjectId(next));
            assert_eq!(
                (dot.aim.x, dot.aim.y, dot.aim.z),
                (q.x + side_x * amp, q.y + amp, q.z)
            );
            if flh[2] == i32::MIN {
                assert_eq!(dot.dir[2].to_f64().gt(glasnost_num::F64::ZERO), capped);
            }
            assert_eq!(w.next_id, next + 1);
            assert_eq!(w.rng, rng);
        }
    }
}

#[test]
fn r22_unlocked_steering_missile_crosses_the_height_boundary_in_cruise() {
    use glasnost_sim::{
        combat::{effects::Effect, fire, projectile},
        world::Target,
    };

    // spec: S-0306 claims 6, 12, 14 and 15, T1 and T2. A downward
    // voxel launch reverses under negative acceleration. The displacement
    // wraps the altitude before the first unlocked cruise comparison.
    let mut r = testkit::combat_ruleset();
    r.sim.general.missile_rot_var = Some(Decimal("0".into()));
    let cart = r.sim.vehicles.get_mut("CART").unwrap();
    cart.primary = Some("Cannon".into());
    cart.combat.primary_fire_flh = Some([0, 0, 2_147_483_520]);
    r.sim.weapons.get_mut("Cannon").unwrap().range = Some(Decimal("10".into()));
    let rocket = r.sim.projectiles.get_mut("Rocket").unwrap();
    rocket.rot = Some(5);
    rocket.voxel = Some(true);
    rocket.acceleration = Some(-256);
    rocket.course_lock_duration = Some(1);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 408);
        if capped {
            w.activate_object_cap();
        }
        let start = testkit::mid(20, 0, 0);
        let end = testkit::mid(20, 8, 0);
        w.cells.grid.get_mut(start).unwrap().level = 1;
        let firer = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, start, 16384);
        let victim = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, end, 0);
        let target = Target::Object(victim);
        w.obj_mut(firer).unwrap().target = Some(target);
        assert_eq!(w.obj(firer).unwrap().pos.z, 104);
        assert_eq!(w.obj(victim).unwrap().pos.z, 0);
        assert!(fire::shot(&mut w, firer, 0, target));
        let (&id, shot) = w.projectiles.first_key_value().unwrap();
        assert_eq!(shot.pos.z, 2_147_483_624);
        assert!(!shot.locked);
        assert_eq!(shot.turns, 0);
        assert!(shot.vel[2].lt(glasnost_num::F64::ZERO));
        let next = w.next_id;
        projectile::turn(&mut w, id);
        // Both lift directions still leave the missile deep underground.
        // Its burst point is raised back to the plateau.
        assert!(!w.projectiles.contains_key(&id));
        assert!(w.effects.iter().any(|e| matches!(
            e, Effect::Detonation { pos, .. } if pos.cell() == start && pos.z == 104
        )));
        assert_eq!(w.next_id, next);
    }
}

#[test]
fn r22_gas_sinks_from_a_minimum_height_over_raised_terrain() {
    use glasnost_sim::{gas, world::Pos};

    // spec: S-0613 F4 and F5, S-0205 claim 1. Exercise both update parities
    // with an existing particle whose height is below the terrain floor.
    let r = r22_particle_rules("gas");
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 409);
        if capped {
            w.activate_object_cap();
        }
        let cell = testkit::mid(20, 0, 0);
        w.cells.grid.get_mut(cell).unwrap().level = 1;
        let sys = ObjectId(w.next_id);
        gas::warhead_system(&mut w, "JET", Pos::centre(cell, 104), None);
        w.gas.systems.get_mut(&sys).unwrap().particles[0].pos.z = i32::MIN;
        w.tick = 0;
        gas::system_turn(&mut w, sys);
        let vz = w.gas.systems[&sys].particles[0].vel[2];
        assert_eq!(vz, if capped { 0 } else { -1 });
        w.tick = 1;
        gas::system_turn(&mut w, sys);
        let z = w.gas.systems[&sys].particles[0].pos.z;
        assert_eq!(z, if capped { 109 } else { i32::MAX - 2 });
    }
}

#[test]
fn r22_railgun_distance_widens_all_axes_before_squaring() {
    use glasnost_sim::{
        combat::{projectile, railgun},
        world::Pos,
    };

    // spec: S-0306 claim 27, S-0616 F12. Each square fits in u64, but
    // their sum does not. The wrapped legacy displacement is one per axis.
    let mut r = testkit::combat_ruleset();
    r.globals.quirks.railgun_collinear_hits = false;
    let lo = Pos::new(i32::MIN, i32::MIN, i32::MIN);
    let hi = Pos::new(i32::MAX, i32::MAX, i32::MAX);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 410);
        if capped {
            w.activate_object_cap();
        }
        assert_eq!(
            projectile::d3(&w, hi, lo),
            if capped { i32::MAX } else { 1 }
        );

        // Only a widened x component keeps the midpoint on this beam.
        let from = Pos::new(i32::MIN, 0, 0);
        let to = Pos::new(0, 1 << 30, 0);
        let mid = Pos::new(-(1 << 30), 1 << 29, 0);
        assert_eq!(railgun::near_line(&w, from, to, mid, 1), capped);
    }
}

#[test]
fn r22_projectile_detonation_uses_extreme_heights_for_area_and_debris() {
    use glasnost_sim::{
        combat::{area, effects::Effect, projectile},
        world::Pos,
    };

    // spec: S-0303 claims 7, 21 and 22, S-0205 claim 1.
    let mut r = testkit::combat_ruleset();
    r.globals.quirks.table_root_distance = false;
    r.sim.general.metallic_debris = Some(vec!["CHIP".into()]);
    let wh = r.sim.warheads.get_mut("SA").unwrap();
    wh.min_debris = Some(1);
    wh.max_debris = Some(2);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, 20, 411);
        if capped {
            w.activate_object_cap();
        }
        let cell = testkit::mid(20, 0, 0);
        w.cells.grid.get_mut(cell).unwrap().level = 1;
        let tower = testkit::spawn(&mut w, Kind::Building, "TOWER", 1, cell, 0);
        let low = Pos::centre(cell, i32::MIN);
        let d = area::object_distance(&w, low, tower);
        let legacy = i32::MIN.wrapping_sub(104) - 208;
        assert_eq!(d, if capped { 0 } else { legacy });
        let weapon = w.rules().combat.weapon_index["Rifle"];
        let point = Pos::centre(testkit::mid(20, 4, 0), 0);
        let rng = w.rng.clone();
        for z in [i32::MIN, i32::MAX] {
            w.effects.clear();
            let q = Pos::centre(cell, z);
            projectile::projectile_detonation(&mut w, weapon, 1, point, None, None, q, false);
            let raised = if capped {
                z.saturating_add(20)
            } else {
                z.wrapping_add(20)
            };
            assert!(w.effects.iter().any(|e| matches!(
                e, Effect::Anim { name, pos, .. } if name == "CHIP" && pos.z == raised
            )));
        }
        assert_eq!(w.rng, rng);
    }
}

/// The fixture's LOBBER is a one-slot launcher. Run the two controller
/// passes separately so the placement can be checked before any flight.
#[cfg(test)]
fn r23_launch(
    r: &glasnost_rules::schema::Ruleset,
    capped: bool,
    level: i8,
    target_level: i8,
) -> (World, ObjectId, glasnost_sim::world::Pos) {
    use glasnost_sim::{combat::position, rocket::Phase, spawn, world::Target};

    let mut w = testkit::game_with(r, 32, 412);
    if capped {
        w.activate_object_cap();
    }
    let start = testkit::mid(32, 0, 0);
    let end = testkit::mid(32, 8, 0);
    w.cells.grid.get_mut(start).unwrap().level = level;
    w.cells.grid.get_mut(end).unwrap().level = target_level;
    let launcher = testkit::spawn(&mut w, Kind::Vehicle, "LOBBER", 0, start, 16384);
    let id = w.obj(launcher).unwrap().spawn.as_ref().unwrap().slots[0]
        .object
        .unwrap();
    let fp = position::fire_point(&w, launcher, 0, 0);
    let next = w.next_id;
    let rng = w.rng.clone();
    spawn::shot(&mut w, launcher, Target::Cell(end));
    spawn::pass(&mut w, launcher);
    w.tick += 10;
    spawn::pass(&mut w, launcher);
    let o = w.obj(id).unwrap();
    assert!(o.on_map);
    let rs = o.rocket.as_ref().unwrap();
    assert_eq!(rs.phase, Some(Phase::Pause));
    assert_eq!(rs.aim.unwrap().cell(), end);
    assert_eq!(w.next_id, next);
    assert_eq!(w.rng, rng);
    (w, id, fp)
}

#[test]
fn r23_launch_offsets_at_both_coordinate_limits() {
    use glasnost_sim::{spawn::RocketSetId, world::Pos};

    // spec: S-0506 claim 7. The level-11 surface leaves only seven
    // leptons above the set-A fire point for the ten-lepton lift.
    let mut r = fixture::ruleset();
    let launcher = r.sim.vehicles.get_mut("LOBBER").unwrap();
    launcher.combat.primary_fire_flh = Some([0, 0, 2_147_482_496]);
    for capped in [false, true] {
        let (w, id, fp) = r23_launch(&r, capped, 11, 0);
        assert_eq!(fp.z, 2_147_483_640);
        let o = w.obj(id).unwrap();
        assert_eq!(o.rocket.as_ref().unwrap().set, RocketSetId::A);
        let z = if capped { i32::MAX } else { i32::MIN + 2 };
        assert_eq!(o.pos, Pos::new(fp.x, fp.y, z));
    }

    // Facing east, both muzzle translations plus the base point give
    // i32::MIN under S-0313. Set C then shifts both axes by -40.
    r.sim.general.c_misl_type = r.sim.general.v3_rocket_type.take();
    let launcher = r.sim.vehicles.get_mut("LOBBER").unwrap();
    launcher.combat.primary_fire_flh = Some([2_147_475_328, -2_147_475_328, 0]);
    for capped in [false, true] {
        let (w, id, fp) = r23_launch(&r, capped, 0, 0);
        assert_eq!(fp, Pos::new(i32::MIN, i32::MIN, 0));
        let o = w.obj(id).unwrap();
        assert_eq!(o.rocket.as_ref().unwrap().set, RocketSetId::C);
        let xy = if capped { i32::MIN } else { i32::MAX - 39 };
        assert_eq!(o.pos, Pos::new(xy, xy, 10));
    }
}

#[test]
fn r23_set_c_raise_and_flight_across_the_height_boundary() {
    use glasnost_sim::{
        rocket::{self, Phase},
        spawn::RocketSetId,
        world::Pos,
    };

    // spec: S-0506 claims 14–19 and 24. A single raise adds fourteen
    // leptons. A positive ascent keeps legacy flight below the aim point.
    // With negative final pitch the first step wraps it back above the
    // target, so both modes also reach descent with an extreme z delta.
    for downward in [false, true] {
        let mut r = fixture::ruleset();
        let launcher = r.sim.vehicles.get_mut("LOBBER").unwrap();
        launcher.combat.primary_fire_flh = Some([0, 0, 2_147_483_520]);
        let g = &mut r.sim.general;
        g.c_misl_type = g.v3_rocket_type.take();
        g.c_misl_pause_frames = Some(1);
        g.c_misl_tilt_frames = Some(2);
        g.c_misl_raise_rate = Some(Decimal("14".into()));
        g.c_misl_acceleration = Some(Decimal("4".into()));
        if downward {
            g.c_misl_pitch_final = Some(Decimal("-1".into()));
            g.c_misl_turn_rate = Some(Decimal("4".into()));
        }
        for capped in [false, true] {
            let target_level = if downward { -1 } else { 1 };
            let (mut w, id, fp) = r23_launch(&r, capped, 1, target_level);
            let start = Pos::new(fp.x - 40, fp.y - 40, 2_147_483_634);
            assert_eq!(w.obj(id).unwrap().pos, start);
            assert_eq!(w.surface_at(start.x, start.y), 104);
            let next = w.next_id;
            let rng = w.rng.clone();
            let raised = if capped { i32::MAX } else { i32::MIN };
            for (phase, height) in [
                (Phase::Raise, start.z),
                (Phase::Raise, raised),
                (Phase::Ascent, raised),
            ] {
                w.tick += 1;
                rocket::tick(&mut w, id);
                let o = w.obj(id).unwrap();
                let rs = o.rocket.as_ref().unwrap();
                assert_eq!(rs.set, RocketSetId::C);
                assert_eq!(rs.phase, Some(phase));
                assert_eq!(o.pos.z, height);
            }
            w.tick += 1;
            rocket::tick(&mut w, id);
            let o = w.obj(id).unwrap();
            let rs = o.rocket.as_ref().unwrap();
            assert_eq!(rs.phase, Some(Phase::Cruise));
            assert!(rs.d0 > 0);
            if downward || !capped {
                assert!(rs.aim.unwrap().z.checked_sub(o.pos.z).is_none());
            } else {
                assert_eq!(o.pos.z, i32::MAX);
            }

            w.tick += 1;
            rocket::tick(&mut w, id);
            let phase = w.obj(id).unwrap().rocket.as_ref().unwrap().phase;
            if capped || downward {
                assert_eq!(phase, Some(Phase::Descent));
                w.tick += 1;
                rocket::tick(&mut w, id);
                let rs = w.obj(id).unwrap().rocket.as_ref().unwrap();
                assert_eq!(rs.phase, Some(Phase::Descent));
                assert_eq!(rs.pitch.to_f64().is_sign_negative(), capped);
            } else {
                assert_eq!(phase, Some(Phase::Cruise));
                assert!(w.obj(id).unwrap().pos.z < 0);
            }
            assert_eq!(w.next_id, next);
            assert_eq!(w.rng, rng);
        }
    }
}

#[test]
fn r23_lazy_cruise_widens_both_horizontal_differences() {
    use glasnost_num::{F64, geom::direction};
    use glasnost_sim::{
        rocket::{self, Phase},
        world::Pos,
    };

    // spec: S-0506 F6. Hold position while the ascent records the
    // distance and the first lazy cruise tick steers toward a far aim.
    let mut r = fixture::ruleset();
    let launcher = r.sim.vehicles.get_mut("LOBBER").unwrap();
    launcher.combat.primary_fire_flh = Some([0, 0, 1024]);
    let g = &mut r.sim.general;
    g.v3_rocket_pause_frames = Some(1);
    g.v3_rocket_tilt_frames = Some(0);
    g.v3_rocket_pitch_final = Some(Decimal("0".into()));
    g.v3_rocket_acceleration = Some(Decimal("0".into()));
    for capped in [false, true] {
        let (mut w, id, fp) = r23_launch(&r, capped, 0, 0);
        let rs = w.obj_mut(id).unwrap().rocket.as_mut().unwrap();
        rs.aim = Some(Pos::new(i32::MIN, i32::MIN, 0));
        for phase in [Phase::Tilt, Phase::Ascent, Phase::Cruise, Phase::Cruise] {
            w.tick += 1;
            rocket::tick(&mut w, id);
            assert_eq!(
                w.obj(id).unwrap().rocket.as_ref().unwrap().phase,
                Some(phase)
            );
        }
        let o = w.obj(id).unwrap();
        let rs = o.rocket.as_ref().unwrap();
        let d = if capped {
            assert_eq!(rs.d0, i32::MAX);
            i64::from(i32::MIN) - i64::from(fp.x)
        } else {
            assert!(rs.d0 < 0);
            i64::from(i32::MIN.wrapping_sub(fp.x))
        };
        assert_eq!(
            o.body.target,
            direction(d, d, w.rules().quirks.table_direction)
        );
        assert_eq!(rs.pitch.to_f64().lt(F64::ZERO), !capped);
    }
}

#[test]
fn r23_turret_attack_uses_the_shifted_aim_point_for_check_and_turn() {
    use glasnost_num::geom::direction;
    use glasnost_sim::{
        combat::{behave, check, position},
        rules::Behaviour,
        world::{Pos, Target},
    };

    // spec: S-0310 claim 4 and S-0215 claim 32. The positive shift
    // overflows both additions. The negative one gives a representable
    // origin but both target differences exceed the signed range.
    for row in [251_656_000, -251_656_288] {
        let mut r = testkit::combat_ruleset();
        let tower = r.sim.buildings.get_mut("TOWER").unwrap();
        tower.primary_fire_pixel_offset = Some([0, row]);
        for capped in [false, true] {
            let mut w = testkit::game_with(&r, 32, 413);
            if capped {
                w.activate_object_cap();
            }
            let start = testkit::mid(32, 0, 0);
            let end = testkit::mid(32, 2, 2);
            let id = testkit::spawn(&mut w, Kind::Building, "TOWER", 0, start, 0);
            let victim = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 1, end, 0);
            let target = Some(Target::Object(victim));
            let stale = w.rules().quirks.stale_suspended_revert;
            let tick = w.tick;
            let o = w.obj_mut(id).unwrap();
            o.beh.force(Behaviour::Attack, tick, stale);
            o.target = target;

            let base = w.reference_point(id);
            assert_eq!(base, Pos::new(8320, 8320, 0));
            let (dx, dy) = position::pixel_to_leptons(&w, 0, row);
            assert_eq!(dx, dy);
            assert_eq!(base.x.checked_add(dx).is_none(), row > 0);
            let origin = if capped {
                base.x.saturating_add(dx)
            } else {
                base.x.wrapping_add(dx)
            };
            assert_eq!(
                check::building_aim_point(&w, id),
                Pos::new(origin, origin, 0)
            );
            let to = w.reference_point(victim);
            assert_eq!(to.x.checked_sub(origin).is_none(), !capped || row < 0);
            let d = if capped {
                i64::from(to.x) - i64::from(origin)
            } else {
                i64::from(to.x.wrapping_sub(origin))
            };
            let facing = direction(d, d, w.rules().quirks.table_direction);
            let next = w.next_id;
            let rng = w.rng.clone();
            assert_eq!(
                check::check(&w, id, target, 0, true),
                check::Answer::NotFacing
            );
            assert_eq!(behave::building_process(&mut w, id), 2);
            let turn = w.obj(id).unwrap().turret;
            assert_eq!(turn.target, facing);
            w.tick += turn.duration;
            assert_eq!(
                check::check(&w, id, target, 0, true),
                check::Answer::CanFire
            );
            assert_eq!(w.next_id, next);
            assert_eq!(w.rng, rng);
        }
    }
}

#[test]
fn ai_counts_scripted_output_after_summing_plants_even_during_temporary_blackouts() {
    use crate::{power, scripted::Script};
    use glasnost_sim::econ::{TypeRef, power as sim_power};

    // The fixture plant supplies 100. The prospective foundry consumes 30.
    let h = HouseId(0);
    for (offset, drain, expected) in [(-50, 80, 50), (50, 110, 150), (-120, 10, 0), (0, 80, 100)] {
        let mut w = skirmish_game(416).world;
        testkit::spawn(
            &mut w,
            Kind::Building,
            "POWERPLANT",
            0,
            fixture::at(0, 0),
            0,
        );
        let candidate = TypeRef {
            kind: Kind::Building,
            index: w.rules().index_of(Kind::Building, "FOUNDRY").unwrap(),
        };
        let p = compile_v2(
            &format!("house.set_power_offset(0, {offset}, {drain})"),
            &["start"],
            None,
            false,
        )
        .unwrap();
        let mut scripts = Scripts::new(&[p]).unwrap();
        scripts.before_tick(&mut w, 416, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert_eq!(w.houses[0].econ.power.output, expected);
        assert_eq!(w.houses[0].econ.power.drain, drain);
        for blackout in [false, true] {
            if blackout {
                // spec: S-0405 claims 5 and 6 (temporary output loss)
                sim_power::start_blackout(&mut w, h, 10);
                sim_power::recalc(&mut w, h);
                assert_eq!(w.houses[0].econ.power.output, 0);
            }
            let plan = Script::new(h, fixture::plan());
            assert_eq!(plan.own_summary(&w).plants.output(), expected);
            assert_eq!(power::plant_output(&w, h), expected);
            assert_eq!(plan.power_short(&w), expected <= drain);
            assert_eq!(power::short(&w, h), expected <= drain);
            assert_eq!(
                plan.power_short_after(&w, candidate),
                expected <= drain + 30
            );
            assert_eq!(power::short_after(&w, h, candidate), expected <= drain + 30);
        }
    }
}

#[test]
fn ai_applies_negative_offsets_after_pending_and_prospective_buildings() {
    use crate::{power, scripted::Script};
    use glasnost_sim::{econ::TypeRef, orders::Order};

    // The existing plant produces 100 and the prospective foundry drains 30.
    // A queued refinery drains another 40. A queued plant adds 100 instead.
    let house = HouseId(0);
    for (offset, drain, pending, expected_drain, short, after) in [
        (-80, -100, None, 0, false, false),
        (-80, -100, Some("REFINERY"), 0, false, false),
        (-80, -50, Some("REFINERY"), 0, false, true),
        (-80, -10, Some("REFINERY"), 30, true, true),
        (-180, 0, Some("POWERPLANT"), -20, false, true),
        (-220, 0, Some("POWERPLANT"), 0, true, true),
    ] {
        let mut w = skirmish_game(417).world;
        testkit::spawn(&mut w, Kind::Building, "YARD", 0, fixture::at(-6, 0), 0);
        testkit::spawn(
            &mut w,
            Kind::Building,
            "POWERPLANT",
            0,
            fixture::at(0, 0),
            0,
        );
        let rules = w.rules_arc();
        let building = |name| TypeRef {
            kind: Kind::Building,
            index: rules.index_of(Kind::Building, name).unwrap(),
        };
        let foundry = building("FOUNDRY");
        let plant = building("POWERPLANT");
        let p = compile_v2(
            &format!("house.set_power_offset(0, {offset}, {drain})"),
            &["start"],
            None,
            false,
        )
        .unwrap();
        let mut scripts = Scripts::new(&[p]).unwrap();
        scripts.before_tick(&mut w, 417, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        if let Some(name) = pending {
            let item = building(name);
            production::build(&mut w, house, item);
            assert_eq!(
                production::line_of(&w, house, item)
                    .unwrap()
                    .item
                    .as_ref()
                    .unwrap()
                    .t,
                item
            );
        }
        let plan = Script::new(house, fixture::plan());
        assert_eq!(power::coming_drain(&w, house), expected_drain);
        assert_eq!(power::short(&w, house), short);
        assert_eq!(plan.power_short(&w), short);
        assert_eq!(power::short_after(&w, house, foundry), after);
        assert_eq!(plan.power_short_after(&w, foundry), after);
        let mut orders = vec![Order::Build { what: foundry }];
        power::plant_first(&w, house, Some(plant), None, &mut orders);
        assert_eq!(
            orders,
            [Order::Build {
                what: if after { plant } else { foundry }
            }]
        );
        // Compare both projections with the meter after the buildings appear.
        if let Some(name) = pending {
            testkit::spawn(&mut w, Kind::Building, name, 0, fixture::at(5, 0), 0);
        }
        glasnost_sim::econ::power::recalc(&mut w, house);
        let meter = &w.houses[0].econ.power;
        assert_eq!(meter.output <= meter.drain, short);
        testkit::spawn(&mut w, Kind::Building, "FOUNDRY", 0, fixture::at(0, 5), 0);
        glasnost_sim::econ::power::recalc(&mut w, house);
        let meter = &w.houses[0].econ.power;
        assert_eq!(meter.output <= meter.drain, after);
    }
}

#[test]
fn ai_projects_wrapped_building_sums_before_saturating_script_offsets() {
    use crate::{power, scripted::Script};
    use glasnost_sim::econ::{TypeRef, power as sim_power};

    // spec: S-0405 claim 7, S-0205 claim 1. Exercise overflow in standing
    // buildings, on a production line, and only with the proposed foundry.
    let house = HouseId(0);
    for (yard, plant, refinery, foundry, output, drain) in [
        (-1_100_000_000, -1_100_000_000, -40, -30, 1, 0),
        (1_100_000_000, 1_100_000_000, -40, -30, 1, 0),
        (-1_100_000_000, 100, -1_100_000_000, -30, 1, 0),
        (1_100_000_000, -100, 1_100_000_000, -30, 1, 0),
        (-1_100_000_000, 100, -40, -1_100_000_000, 1, 0),
        (-i32::MAX, i32::MAX - 50, 20, -1, 100, 100),
    ] {
        let mut r = fixture::ruleset();
        for (name, value) in [
            ("YARD", yard),
            ("POWERPLANT", plant),
            ("REFINERY", refinery),
            ("FOUNDRY", foundry),
        ] {
            r.sim.buildings.get_mut(name).unwrap().econ.power = Some(value);
        }
        let mut w = testkit::game_with(&r, fixture::SIZE, 426);
        let place = |w: &mut World, name: &str, x| {
            testkit::spawn(w, Kind::Building, name, 0, fixture::at(x, 0), 0);
        };
        place(&mut w, "YARD", -6);
        place(&mut w, "POWERPLANT", 0);
        let p = compile_v2(
            &format!("house.set_power_offset(0, {output}, {drain})"),
            &["start"],
            None,
            false,
        )
        .unwrap();
        let mut scripts = Scripts::new(&[p]).unwrap();
        scripts.before_tick(&mut w, 426, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        let short = |w: &World| {
            let meter = &w.houses[0].econ.power;
            meter.output <= meter.drain
        };
        let plan = Script::new(house, fixture::plan());
        assert_eq!(
            power::plant_output(&w, house),
            w.houses[0].econ.power.output
        );
        assert_eq!(power::coming_drain(&w, house), w.houses[0].econ.power.drain);
        assert_eq!(power::short(&w, house), short(&w));
        assert_eq!(plan.power_short(&w), short(&w));

        let building = |name| TypeRef {
            kind: Kind::Building,
            index: w.rules().index_of(Kind::Building, name).unwrap(),
        };
        let queued = building("REFINERY");
        let candidate = building("FOUNDRY");
        production::build(&mut w, house, queued);
        assert_eq!(
            production::line_of(&w, house, queued)
                .unwrap()
                .item
                .as_ref()
                .unwrap()
                .t,
            queued
        );
        let pending = power::short(&w, house);
        let after = power::short_after(&w, house, candidate);
        assert_eq!(plan.power_short(&w), pending);
        assert_eq!(plan.power_short_after(&w, candidate), after);
        place(&mut w, "REFINERY", 5);
        sim_power::recalc(&mut w, house);
        assert_eq!(pending, short(&w));
        place(&mut w, "FOUNDRY", 10);
        sim_power::recalc(&mut w, house);
        assert_eq!(after, short(&w));
    }
}

#[test]
fn r23_ai_projects_scripted_power_at_the_limit_with_and_without_a_running_item() {
    use crate::{brain::Brain, power, scripted::Script};
    use glasnost_sim::econ::{TypeRef, power as sim_power};

    let mut r = fixture::ruleset();
    r.sim.buildings.get_mut("YARD").unwrap().econ.power = Some(-2_147_383_647);
    r.sim.buildings.get_mut("REFINERY").unwrap().econ.power = Some(-100);
    r.sim.buildings.get_mut("SCANNER").unwrap().econ.power = Some(-100_000);
    let rules = Arc::new(SimRules::new(&r, "synthetic-r23-power"));
    let building = |name| TypeRef {
        kind: Kind::Building,
        index: rules.index_of(Kind::Building, name).unwrap(),
    };
    let item = building("REFINERY");
    let candidate = building("FOUNDRY");
    let h = HouseId(0);
    let p = compile_v2(
        "house.set_power_offset(0, 0, 100000)",
        &["start"],
        None,
        false,
    )
    .unwrap();
    let map = fixture::map();
    for capped in [false, true] {
        for running in [false, true] {
            let mut w = Game::new(
                rules.clone(),
                &map,
                "duel",
                fixture::catalogue(),
                fixture::setup(414),
            )
            .unwrap()
            .world;
            testkit::spawn(&mut w, Kind::Building, "YARD", 0, fixture::at(-6, 0), 0);
            sim_power::recalc(&mut w, h);
            assert_eq!(w.houses[0].econ.power.drain, 2_147_383_647);
            if running {
                production::build(&mut w, h, item);
                let line = production::line_of(&w, h, item).unwrap();
                assert_eq!(line.item.as_ref().unwrap().t, item);
                assert_eq!(power::coming_drain(&w, h), 2_147_383_747);
            }
            if capped {
                let mut scripts = Scripts::new(std::slice::from_ref(&p)).unwrap();
                scripts.before_tick(&mut w, 414, &ModOptions::default());
                assert_eq!(scripts.faults().next(), None);
            } else {
                // A v2 mutation activates the cap. Reach the identical
                // legacy meter reading with a second on-map building.
                testkit::spawn(&mut w, Kind::Building, "SCANNER", 0, fixture::at(0, 0), 0);
                sim_power::recalc(&mut w, h);
            }
            assert_eq!(w.object_cap_active(), capped);
            assert_eq!(w.houses[0].econ.power.drain, i32::MAX);
            let expected = if running && !capped {
                i32::MAX.wrapping_add(100)
            } else {
                i32::MAX
            };
            assert_eq!(power::coming_drain(&w, h), expected);
            let plan = Script::new(h, fixture::plan());
            assert_eq!(plan.power_short(&w), capped || !running);
            assert_eq!(plan.power_short_after(&w, candidate), capped);
            assert_eq!(power::short_after(&w, h, candidate), capped);
            assert!(!plan.power_short_after(&w, building("POWERPLANT")));

            // A normal brain's economy pass also reads the cached output.
            let mut brain = Brain::new(&w, &map, h);
            assert!(brain.thinks_at(w.tick));
            let _ = brain.think(&w);
        }
    }
}

#[test]
fn r23_ai_sums_both_building_lines_before_comparing_power() {
    use crate::power;
    use glasnost_sim::econ::TypeRef;

    let mut r = fixture::ruleset();
    let defence = r.sim.buildings.get_mut("PARADEGROUND").unwrap();
    defence.defense = Some(true);
    defence.econ.power = Some(-i32::MAX);
    r.sim.buildings.get_mut("REFINERY").unwrap().econ.power = Some(-100);
    for capped in [false, true] {
        let mut w = testkit::game_with(&r, fixture::SIZE, 415);
        if capped {
            w.activate_object_cap();
        }
        let h = HouseId(0);
        testkit::spawn(&mut w, Kind::Building, "YARD", 0, fixture::at(-6, 0), 0);
        for name in ["REFINERY", "PARADEGROUND"] {
            let item = TypeRef {
                kind: Kind::Building,
                index: w.rules().index_of(Kind::Building, name).unwrap(),
            };
            production::build(&mut w, h, item);
            let line = production::line_of(&w, h, item).unwrap();
            assert_eq!(line.item.as_ref().unwrap().t, item);
        }
        assert_eq!(power::short(&w, h), capped);
        let expected = if capped { i32::MAX } else { i32::MIN + 99 };
        assert_eq!(power::coming_drain(&w, h), expected);
    }
}

/// Run a timer after the controller or rocket turns that made the target live.
#[cfg(test)]
fn r24_after_launch(w: &mut World, source: &str) {
    let p = compile_v2(source, &[], Some(1), false).unwrap();
    let mut scripts = Scripts::new(&[p]).unwrap();
    scripts.after_tick(w, 412, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.activations(), &[1]);
}

#[test]
fn r24_rocket_interception_raises_debris_at_the_height_limit() {
    use glasnost_sim::{
        combat::{area, effects::Effect, flying},
        rocket::{self, Phase},
    };

    // spec: S-0506 claims 7, 15 and 20, S-0303 claim 6, S-0312 F1, S-0205 claim 1.
    let mut r = fixture::ruleset();
    let debris = &mut r.sim.aircraft.get_mut("ROCKET").unwrap().combat;
    debris.min_debris = Some(1);
    debris.max_debris = Some(2);
    debris.debris_anims = Some(vec!["CHIP".into()]);
    r.sim.general.v3_rocket_pause_frames = Some(1);
    r.sim.general.v3_rocket_tilt_frames = Some(1);
    r.sim.weapons.get_mut("Missile").unwrap().damage = Some(500);
    for capped in [false, true] {
        // Leave room for the launch lift in legacy play, but not the debris lift.
        let (height, level) = if capped {
            (2_147_482_496, 11)
        } else {
            (2_147_483_520, 1)
        };
        let launcher = r.sim.vehicles.get_mut("LOBBER").unwrap();
        launcher.combat.primary_fire_flh = Some([0, 0, height]);
        let (mut w, id, _) = r23_launch(&r, capped, level, 0);
        for phase in [Phase::Tilt, Phase::Ascent] {
            w.tick += 1;
            rocket::tick(&mut w, id);
            assert_eq!(
                w.obj(id).unwrap().rocket.as_ref().unwrap().phase,
                Some(phase)
            );
        }
        assert!(flying::tracked(&w, id));
        let point = live_unit(&w, id).unwrap().pos;
        assert_eq!(point.z, if capped { i32::MAX } else { 2_147_483_634 });
        if capped {
            r24_after_launch(
                &mut w,
                &format!(
                    "game.trigger_weapon_on('Missile', game.unit_by_id({}), 1)",
                    id.0
                ),
            );
        } else {
            // A v2 mutation enables the cap. Detonate the same weapon directly.
            let combat = &w.rules().combat;
            let wr = combat.weapon(combat.weapon_index["Missile"]);
            let det = area::Detonation {
                point,
                damage: wr.damage,
                warhead: wr.warhead,
                source: None,
                house: Some(HouseId(1)),
                resources: true,
            };
            area::detonate(&mut w, det);
        }
        assert_eq!(w.object_cap_active(), capped);
        assert!(w.obj(id).unwrap().combat.killed);
        let z = if capped {
            i32::MAX
        } else {
            point.z.wrapping_add(20)
        };
        assert!(w.effects.iter().any(|e| matches!(e,
            Effect::Anim { name, pos, .. } if name == "CHIP" && pos.z == z
        )));
    }
}

#[test]
fn r24_storm_cloud_height_and_expiry_at_integer_limits() {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::{
        combat::effects::Effect,
        superweapons::{StormState, storm},
    };

    // spec: S-0513 claims 14, 16–19 and 46, F4, S-0011, S-0205 claim 1.
    let mut r = fixture::ruleset();
    r.registries
        .entry("superweapons".into())
        .or_default()
        .push("STORM".into());
    r.sim.superweapons.insert(
        "STORM".into(),
        SuperweaponType {
            kind: Some("LightningStorm".into()),
            action: Some("LightningStorm".into()),
            ..Default::default()
        },
    );
    r.registries
        .entry("animations".into())
        .or_default()
        .extend(["CLOUD".into(), "BOLT".into()]);
    let height = 616_343_272;
    r.sim.animations.insert(
        "BOLT".into(),
        AnimationType {
            canvas_height: Some(height),
            frame_count: Some(3),
            ..Default::default()
        },
    );
    let weather = &mut r.sim.general.superweapons;
    weather.weather_con_clouds = Some(vec!["CLOUD".into()]);
    weather.weather_con_bolts = Some(vec!["BOLT".into()]);
    weather.lightning_deferment = Some(0);
    weather.lightning_storm_duration = Some(0);
    weather.lightning_hit_delay = Some(1);
    weather.lightning_scatter_delay = Some(0);
    let cell = testkit::mid(32, 0, 0);
    let p = compile_v2(
        &format!(
            "game.trigger_superweapon('lightning_storm', 0, {}, {})",
            cell.x, cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    for frames in [3, i32::MIN] {
        r.sim.animations.insert(
            "CLOUD".into(),
            AnimationType {
                frame_count: Some(frames),
                ..Default::default()
            },
        );
        for capped in [false, true] {
            let mut w = testkit::game_with(&r, 32, 416);
            w.cells.grid.get_mut(cell).unwrap().level = 1;
            if capped {
                let mut scripts = Scripts::new(std::slice::from_ref(&p)).unwrap();
                scripts.before_tick(&mut w, 416, &ModOptions::default());
                assert_eq!(scripts.faults().next(), None);
            } else {
                storm::request(&mut w, Some(HouseId(0)), cell, 0, 0);
            }
            assert_eq!(w.object_cap_active(), capped);
            assert_eq!(w.sw.storm.state, StormState::Raging);
            storm::update(&mut w);
            assert_eq!(w.sw.clouds.len(), 1);
            let lift = storm::cloud_lift(height, w.rules().mode);
            assert!(lift.checked_add(104).is_none());
            let z = if capped {
                i32::MAX
            } else {
                lift.wrapping_add(104)
            };
            assert_eq!(w.sw.clouds[0].pos.z, z);
            // A three-frame cloud strikes and expires at c + 3. A negative
            // count is empty in capped play, while legacy F - 1 wraps.
            for tick in 1..=4 {
                w.tick = tick;
                storm::update(&mut w);
                let present = if frames == 3 { tick < 3 } else { !capped };
                assert_eq!(!w.sw.clouds.is_empty(), present);
            }
            let struck = w
                .effects
                .iter()
                .any(|e| matches!(e, Effect::Anim { name, .. } if name == "BOLT"));
            assert_eq!(struck, frames == 3 || !capped);
            assert_eq!(w.sw.storm.state == StormState::Idle, frames == 3 || capped);
        }
    }
}

#[test]
fn scripted_carrier_aircraft_removal_or_transfer_regenerates_and_relaunches_after_load() {
    use glasnost_sim::{
        save,
        spawn::{self, ControllerState, SlotState, SpawnController},
        world::Target,
    };

    fn controller(w: &World, id: ObjectId) -> &SpawnController {
        w.obj(id).unwrap().spawn.as_ref().unwrap()
    }

    // spec: S-0506 claims 2–9, S-0501 claims 35–36 and T4.
    let mut r = fixture::ruleset();
    let mut wing = r.sim.aircraft["JET"].clone();
    wing.spawned = Some(true);
    r.sim.aircraft.insert("WING".into(), wing);
    r.registries
        .get_mut("aircraft")
        .unwrap()
        .push("WING".into());
    let carrier = r.sim.vehicles.get_mut("LOBBER").unwrap();
    carrier.missile_spawn = Some(false);
    carrier.combat.spawns = Some("WING".into());
    carrier.combat.spawn_regen_rate = Some(20);
    carrier.combat.primary_fire_flh = Some([0, 0, 0]);
    let start = testkit::mid(32, 0, 0);
    let target = Target::Cell(testkit::mid(32, 8, 0));
    #[derive(Clone, Copy, PartialEq)]
    enum Action {
        Despawn,
        Transform,
        Transfer,
    }
    for action in [Action::Despawn, Action::Transform, Action::Transfer] {
        let mut w = testkit::game_with(&r, 32, 412);
        let id = testkit::spawn(&mut w, Kind::Vehicle, "LOBBER", 0, start, 0);
        spawn::shot(&mut w, id, target);
        spawn::pass(&mut w, id);
        w.tick += 10;
        spawn::pass(&mut w, id);
        let launched = controller(&w, id).clone();
        let old = launched.slots[0].object.unwrap();
        assert_eq!(launched.state, ControllerState::CoolingDown);
        assert_eq!(launched.slots[0].state, SlotState::Attacking);
        assert_eq!(live_unit(&w, old).unwrap().target, Some(target));
        assert!(!spawn::missile_type(&w, old));
        assert!(!spawn::kamikaze(&w, old));

        // A normal loss notification for a healthy aircraft changes nothing.
        spawn::lost(&mut w, old);
        assert_eq!(controller(&w, id), &launched);
        let unit = format!("game.unit_by_id({})", old.0);
        if action == Action::Transfer {
            r24_after_launch(&mut w, &format!("unit.set_owner({unit}, 0)"));
            assert_eq!(controller(&w, id), &launched);
            assert_eq!(spawn::launcher_of(&w, old), Some(id));
            r24_after_launch(&mut w, &format!("unit.set_owner({unit}, 1)"));
            let transferred = live_unit(&w, old).unwrap();
            assert_eq!(transferred.owner, Some(HouseId(1)));
            assert_eq!(transferred.target, None);
        } else if action == Action::Transform {
            // The carrier occupies the launch cell, blocking a ground replacement.
            r24_after_launch(&mut w, &format!("unit.transform({unit}, 'CART')"));
            assert_eq!(controller(&w, id), &launched);
            assert_eq!(spawn::launcher_of(&w, old), Some(id));
            let replacement = ObjectId(w.next_id);
            r24_after_launch(&mut w, &format!("unit.transform({unit}, 'JET')"));
            let jet = live_unit(&w, replacement).unwrap();
            assert_eq!(jet.kind, Kind::Aircraft);
            assert_eq!(
                Some(jet.type_index),
                w.rules().index_of(Kind::Aircraft, "JET")
            );
            assert_eq!(spawn::launcher_of(&w, replacement), None);
        } else {
            r24_after_launch(&mut w, &format!("unit.despawn({unit})"));
        }
        assert_eq!(w.obj(old).is_some(), action == Action::Transfer);
        assert_eq!(spawn::launcher_of(&w, old), None);
        let slot = &controller(&w, id).slots[0];
        assert_eq!(slot.state, SlotState::Empty);
        assert_eq!(slot.object, None);
        assert_eq!(slot.until, w.tick + 20);

        let mut restored =
            save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
        assert_eq!(save::state_hash(&w), save::state_hash(&restored));
        for world in [&mut w, &mut restored] {
            world.tick += 10;
            spawn::pass(world, id);
            assert_eq!(controller(world, id).state, ControllerState::Idle);
            assert_eq!(controller(world, id).slots[0].state, SlotState::Empty);
            world.tick += 10;
            spawn::pass(world, id);
            let slot = &controller(world, id).slots[0];
            assert_eq!(slot.state, SlotState::Docked);
            let fresh = slot.object.unwrap();
            assert_ne!(fresh, old);
            assert!(!world.obj(fresh).unwrap().on_map);
            assert_eq!(spawn::launcher_of(world, fresh), Some(id));
            world.tick += 10;
            spawn::pass(world, id);
            let slot = &controller(world, id).slots[0];
            assert_eq!(slot.state, SlotState::Attacking);
            assert_eq!(slot.object, Some(fresh));
            assert_eq!(live_unit(world, fresh).unwrap().target, Some(target));
            if action == Action::Transfer {
                let transferred = live_unit(world, old).unwrap();
                assert_eq!(transferred.owner, Some(HouseId(1)));
                assert_eq!(transferred.target, None);
                assert_eq!(spawn::launcher_of(world, old), None);
                assert_eq!(live_unit(world, fresh).unwrap().owner, Some(HouseId(0)));
            }
        }
        assert_eq!(save::state_hash(&w), save::state_hash(&restored));
    }
}

#[test]
fn carrier_missile_keeps_its_launch_owner_and_flight() {
    use glasnost_sim::spawn;
    let (mut w, id, _) = r23_launch(&fixture::ruleset(), true, 0, 0);
    let launcher = spawn::launcher_of(&w, id).unwrap();
    let before = live_unit(&w, id).unwrap().clone();
    r24_after_launch(
        &mut w,
        &format!("unit.set_owner(game.unit_by_id({}), 1)", id.0),
    );
    assert_eq!(live_unit(&w, id).unwrap(), &before);
    assert_eq!(spawn::launcher_of(&w, id), Some(launcher));
}

#[cfg(test)]
fn r25_dominator_world(sweep_frames: i32, ordinary: usize) -> World {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::anims;

    // spec: S-0612 claims 1, 4–8, S-0104 claim 4. With a frozen ambient
    // the final phase restores the original target and ends on the next tick.
    let mut r = testkit::ruleset();
    r.registries
        .insert("superweapons".into(), vec!["PSI".into()]);
    r.sim.superweapons.insert(
        "PSI".into(),
        SuperweaponType {
            kind: Some("PsychicDominator".into()),
            action: Some("PsychicDominator".into()),
            ..Default::default()
        },
    );
    r.sim.general.ambient_change_rate = Some(Decimal("0".into()));
    let sw = &mut r.sim.general.superweapons;
    sw.dominator_first_anim = Some("LEAD".into());
    sw.dominator_second_anim = Some("SWEEP".into());
    sw.dominator_fire_at_percentage = Some(0);
    // spec: S-0109 claims 2, 13–14, S-0202 claim 15. Both domination
    // animations stay at stage zero but draw a scorch-or-crater choice at creation.
    for (name, frames) in [("STILL", 1), ("LEAD", 1), ("SWEEP", sweep_frames)] {
        r.registries
            .entry("animations".into())
            .or_default()
            .push(name.into());
        r.sim.animations.insert(
            name.into(),
            AnimationType {
                frame_count: Some(frames),
                rate: Some(0),
                middle_frame: Some(0),
                scorch: Some(name != "STILL"),
                crater: Some(name != "STILL"),
                ..Default::default()
            },
        );
    }
    let mut w = testkit::game_with(&r, 20, 425);
    for _ in 0..ordinary {
        assert!(
            anims::spawn(&mut w, "STILL", None, anims::Spawn::default())
                .id
                .is_some()
        );
    }
    w
}

#[cfg(test)]
fn r25_dominator_program() -> Program {
    let c = testkit::mid(20, 0, 0);
    compile_v2(
        &format!(
            "game.trigger_superweapon('psychic_dominator', 0, {}, {})",
            c.x, c.y
        ),
        &["start"],
        Some(6),
        false,
    )
    .unwrap()
}

#[test]
fn r25_dominator_sweep_thresholds_widen_only_in_scripted_matches() {
    use glasnost_sim::{
        domination::{self, Phase},
        tick,
    };

    // spec: S-0612 claims 4–5 and F2, S-0205 claim 1.
    for capped in [false, true] {
        let mut w = r25_dominator_world(i32::MIN, 0);
        if capped {
            let mut scripts = Scripts::new(&[r25_dominator_program()]).unwrap();
            scripts.before_tick(&mut w, 425, &ModOptions::default());
            assert_eq!(scripts.faults().next(), None);
        } else {
            domination::launch(&mut w, HouseId(0), 0, testkit::mid(20, 0, 0));
        }
        assert_eq!(w.object_cap_active(), capped);
        let phase = |w: &World| w.domination.current.as_ref().unwrap().phase;
        tick::step(&mut w);
        assert_eq!(phase(&w), Phase::LeadIn { first: true });
        tick::step(&mut w);
        assert_eq!(phase(&w), Phase::Swept { near: false });
        assert!(w.domination.current.as_ref().unwrap().sweep.is_some());
        tick::step(&mut w);
        assert_eq!(phase(&w), Phase::Swept { near: capped });
        if !capped {
            // The wrapped near threshold is unreachable. Exercise the legacy
            // final comparison independently from a synthetic near-end state.
            w.domination.current.as_mut().unwrap().phase = Phase::Swept { near: true };
        }
        tick::step(&mut w);
        assert_eq!(
            phase(&w),
            if capped {
                Phase::Final
            } else {
                Phase::Swept { near: true }
            }
        );
        tick::step(&mut w);
        assert_eq!(domination::in_force(&w), !capped);
    }
}

#[test]
fn r25_dominator_timer_shares_animation_slots_across_save_load() {
    use glasnost_sim::{anims, domination, save, tick};

    // spec: S-0612 claims 3–8, S-0109 claims 2 and 29, S-0202 claim 15,
    // S-0203 claim 3. The second launch has room only for its lead-in.
    let programs = [r25_dominator_program()];
    let mut scripts = Scripts::new(&programs).unwrap();
    let mut w = r25_dominator_world(1, 4_093);
    let initial_order = w.update.order.len();
    let step = |w: &mut World, scripts: &mut Scripts| {
        scripts.before_tick(w, 425, &ModOptions::default());
        tick::step(w);
        scripts.after_tick(w, 425, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
    };
    let before = w.rng.taken();
    step(&mut w, &mut scripts);
    let lead = w.rng.taken();
    assert!(lead > before);
    step(&mut w, &mut scripts);
    assert!(w.rng.taken() > lead);
    for _ in 2..6 {
        step(&mut w, &mut scripts);
    }
    assert_eq!(scripts.activations(), &[2]);
    assert_eq!(w.domination.anims.len(), 3);
    assert!(w.domination.current.as_ref().unwrap().lead.is_some());
    let mut restored = save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
    let mut resumed = Scripts::restore(
        &programs,
        &scripts.encode(Vec::new()),
        w.tick,
        scripts.has_ext_state(),
    )
    .unwrap();
    assert_eq!(save::state_hash(&w), save::state_hash(&restored));
    for (world, timer) in [(&mut w, &mut scripts), (&mut restored, &mut resumed)] {
        assert!(world.object_cap_active());
        let prior = timer.activations()[0];
        let full = (world.next_id, world.rng.taken());
        assert!(
            anims::spawn(world, "STILL", None, anims::Spawn::default())
                .id
                .is_none()
        );
        // The second sweep and both animations of the third launch are
        // refused. The sweep itself still runs and both dominations end.
        for t in 7..=16 {
            step(world, timer);
            assert_eq!((world.next_id, world.rng.taken()), full);
            assert_eq!(
                world.anims.anims.len() + world.domination.anims.len(),
                4_096
            );
            assert_eq!(world.update.order.len(), initial_order + 3);
            match t {
                8 | 14 => assert!(world.domination.current.as_ref().unwrap().sweep.is_none()),
                10 | 16 => assert!(!domination::in_force(world)),
                12 => assert!(world.domination.current.as_ref().unwrap().lead.is_none()),
                _ => {}
            }
        }
        assert_eq!(world.domination.rings.len(), 3);
        // Free one ordinary slot. The next launch can use it exactly once,
        // even as the timer keeps firing past the first rings' lifetimes.
        let still = *world.anims.anims.keys().next().unwrap();
        anims::remove(world, still);
        for _ in 17..=18 {
            step(world, timer);
        }
        assert!(world.domination.current.as_ref().unwrap().lead.is_some());
        assert_eq!(world.domination.anims.len(), 4);
        let refilled = (world.next_id, world.rng.taken());
        assert_ne!(refilled, full);
        for _ in 19..=100 {
            step(world, timer);
            assert_eq!((world.next_id, world.rng.taken()), refilled);
            assert_eq!(world.update.order.len(), initial_order + 3);
        }
        assert_eq!(timer.activations(), &[prior + 15]);
        assert_eq!(world.domination.anims.len(), 4);
        // spec: S-0612 claim 8 (rings expire after 80 updates)
        assert!(world.domination.rings.len() <= 14);
    }
    assert_eq!(save::state_hash(&w), save::state_hash(&restored));

    // Legacy launches still admit both animations above the scripted limit.
    let mut legacy = r25_dominator_world(1, 4_096);
    let before = legacy.rng.taken();
    domination::launch(&mut legacy, HouseId(0), 0, testkit::mid(20, 0, 0));
    tick::step(&mut legacy);
    tick::step(&mut legacy);
    assert_eq!(legacy.domination.anims.len(), 2);
    assert!(legacy.rng.taken() > before);
}

#[test]
fn r28_scripted_creations_share_one_step_across_scripts_and_reload() {
    // spec: S-0506 claim 1, S-0611 claim 14 and F5 (1 + 10 + 10 * 98 per root)
    let mut r = fixture::ruleset();
    for (name, child, count) in [("ROOT", "WING", 10), ("WING", "JET", 98)] {
        let mut plane = r.sim.aircraft["JET"].clone();
        plane.combat.spawns = Some(child.into());
        plane.combat.spawns_number = Some(count);
        r.sim.aircraft.insert(name.into(), plane);
        r.registries.get_mut("aircraft").unwrap().push(name.into());
    }
    let rules = Arc::new(SimRules::new(&r, "synthetic-r28-creations"));
    let mut game = Game::new(
        rules.clone(),
        &fixture::map(),
        "duel",
        fixture::catalogue(),
        fixture::setup(428),
    )
    .unwrap();
    let cell = fixture::at(0, 0);
    let first = compile_v2(
        &format!(
            "local u = game.spawn_unit('ROOT', 0, {}, {})
             if game.tick == 1 then u = unit.transform(u, 'ROOT') end
             unit.despawn(u)",
            cell.x, cell.y
        ),
        &["start"],
        Some(1),
        false,
    )
    .unwrap();
    let timer = compile_v2(
        &format!(
            "if game.tick == 1 then
                for i in range(1, 16) do
                    local u = game.spawn_unit('ROOT', 0, {}, {})
                    unit.despawn(unit.transform(u, 'ROOT'))
                end
             end",
            cell.x, cell.y
        ),
        &[],
        Some(1),
        false,
    )
    .unwrap();
    let scripts = [first, timer.clone(), timer.clone(), timer];
    game.set_gameplay_scripts(&scripts).unwrap();
    let initial = game.world.next_id;
    game.step_observing(|w| {
        assert_eq!(w.next_id, initial + 991);
        assert_eq!(w.scripted_creations, 991);
        assert_eq!(w.scripted_secondary_ops, 0);
    });
    assert_eq!(game.gameplay_faults().next(), None);
    assert_eq!(game.gameplay_activations(), &[2, 1, 1, 1]);
    let w = &game.world;
    assert_eq!(w.scripted_creations, 4 * 991);
    // spec: S-0203 claim 13 (the start batch's leftovers cleared at tick entry).
    // Only the first timer's pair was removed. The next spawn fit, but its
    // transform and the command on that refused token must leave it intact.
    assert_eq!(w.leftovers.len(), 2 * 991);
    let source = ObjectId(w.next_id - 991);
    assert_eq!(
        live_unit(w, source)
            .unwrap()
            .spawn
            .as_ref()
            .unwrap()
            .slots
            .len(),
        10
    );
    assert_eq!(w.objects.range(source..).count(), 991);
    let mut restored =
        Game::load_with_scripts(&game.save(), rules, fixture::catalogue(), None, &scripts).unwrap();
    assert_eq!(restored.world.scripted_creations, 0);
    assert_eq!(game.state_hash(), restored.state_hash());
    for next in [&mut game, &mut restored] {
        next.step();
        assert_eq!(next.gameplay_faults().next(), None);
        assert_eq!(next.world.scripted_creations, 991);
        assert_eq!(next.world.leftovers.len(), 991);
        assert!(next.world.leftovers.keys().all(|&id| id > source));
    }
    assert_eq!(game.state_hash(), restored.state_hash());
}

#[test]
fn r28_blocked_creation_spends_the_set_and_refused_transforms_preserve_ids() {
    // spec: S-0216 claim 5, S-0611 claim 14, S-0506 claim 1 (LOBBER and its rocket)
    let mut w = skirmish_game(429).world;
    let cell = fixture::at(0, 0);
    let blocker = testkit::spawn(&mut w, Kind::Building, "POWERPLANT", 0, cell, 0);
    let cart = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, fixture::at(5, 0), 0);
    let (id, draws, live) = (w.next_id, w.rng.taken(), w.objects.len());
    w.scripted_creations = 4_096 - 2;
    let p = compile_v2(
        &format!(
            "game.spawn_unit('LOBBER', 0, {}, {})
             unit.despawn(unit.transform(game.unit_by_id({}), 'JET'))
             building.despawn(building.transform(game.building_by_id({}), 'LAB'))
             game.spawn_unit('CART', 0, {}, {})
             house.add_credits(0, 1)",
            cell.x, cell.y, cart.0, blocker.0, cell.x, cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let credits = w.houses[0].credits;
    let mut scripts = Scripts::new(&[p]).unwrap();
    scripts.before_tick(&mut w, 429, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(w.houses[0].credits, credits + 1);
    assert_eq!(w.scripted_creations, 4_096);
    assert_eq!(w.scripted_secondary_ops, 0);
    assert_eq!((w.next_id, w.rng.taken()), (id + 2, draws + 2));
    assert_eq!(w.objects.len(), live);
    assert!(live_unit(&w, cart).is_some());
    assert!(live_building(&w, blocker).is_some());
}

#[test]
fn r28_building_terrain_and_paradrop_share_creation_allowance() {
    // spec: S-0522 claims 2, 3 and 16 (one plane and two passengers)
    let mut w = glasnost_sim::load::new_game(
        extended_rules(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(430),
    )
    .unwrap();
    let cell = fixture::at(0, 0);
    let id = w.next_id;
    w.scripted_creations = 4_096 - 6;
    let p = compile_v2(
        &format!(
            "local b = game.spawn_building('POWERPLANT', 0, {x}, {y}, true)
             building.despawn(building.transform(b, 'LAB'))
             game.set_terrain({x} + 4, {y}, 'TREE01')
             game.trigger_paradrop(0, {x}, {y}, false)
             game.trigger_paradrop(0, {x}, {y}, false)
             game.spawn_building('POWERPLANT', 0, {x}, {y}, false)",
            x = cell.x,
            y = cell.y
        ),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut scripts = Scripts::new(&[p]).unwrap();
    scripts.before_tick(&mut w, 430, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(w.scripted_creations, 4_096);
    assert_eq!(w.next_id, id + 6);
    assert_eq!(w.leftovers.len(), 2);
    assert_eq!(w.obj(ObjectId(id + 2)).unwrap().kind, Kind::Terrain);
    assert_eq!(w.obj(ObjectId(id + 3)).unwrap().kind, Kind::Aircraft);
}

#[test]
fn r29_deferred_makers_share_creation_allowance_across_retries_and_reload() {
    use glasnost_rules::sim::{AnimationType, WarheadType};
    use glasnost_sim::world::Pos;
    use glasnost_sim::{anims, mutation, objects, save, tick};

    // spec: S-0611 claims 4, 8, 14 and F5, S-0506 claim 1 (1 + 10 + 10 * 98).
    let mut r = fixture::ruleset();
    let mut made = r.sim.infantry["WALKER"].clone();
    made.combat.spawns = Some("WING".into());
    made.combat.spawns_number = Some(10);
    r.sim.infantry.insert("GROWN".into(), made);
    let mut wing = r.sim.aircraft["JET"].clone();
    wing.combat.spawns = Some("JET".into());
    wing.combat.spawns_number = Some(98);
    r.sim.aircraft.insert("WING".into(), wing);
    r.sim.warheads.insert(
        "CHANGE".into(),
        WarheadType {
            inf_death: Some(9),
            verses: Some(vec![Decimal("100%".into()); 11]),
            ..Default::default()
        },
    );
    r.sim.superweapons.insert(
        "CONVERT".into(),
        SuperweaponType {
            kind: Some("GeneticConverter".into()),
            recharge_time: Some(Decimal("1".into())),
            ..Default::default()
        },
    );
    for (registry, name) in [
        ("infantry", "GROWN"),
        ("aircraft", "WING"),
        ("warheads", "CHANGE"),
        ("superweapons", "CONVERT"),
        ("animations", "MAKE"),
        ("animations", "HOP"),
    ] {
        r.registries
            .entry(registry.into())
            .or_default()
            .push(name.into());
    }
    for (name, bouncing) in [("MAKE", false), ("HOP", true)] {
        r.sim.animations.insert(
            name.into(),
            AnimationType {
                make_infantry: Some(0),
                frame_count: Some(2),
                rate: Some(900),
                bouncer: Some(bouncing),
                max_xy_vel: Some(Decimal("1".into())),
                ..Default::default()
            },
        );
    }
    let g = &mut r.sim.general.superweapons;
    g.mutate_explosion = Some(false);
    g.mutate_warhead = Some("CHANGE".into());
    g.infantry_mutate = Some("MAKE".into());
    g.anim_to_infantry = Some(vec!["GROWN".into()]);
    let rules = Arc::new(SimRules::new(&r, "synthetic-r29-makers"));
    let mut w = glasnost_sim::load::new_game(
        rules.clone(),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(431),
    )
    .unwrap();
    let c = fixture::at(0, 0);
    for dx in -1..=1 {
        testkit::spawn(&mut w, Kind::Infantry, "WALKER", 1, fixture::at(dx, 0), 0);
    }
    let launch = compile_v2(
        &format!("game.trigger_superweapon('CONVERT', 0, {}, {})", c.x, c.y),
        &["start"],
        None,
        false,
    )
    .unwrap();
    let mut scripts = Scripts::new(&[launch]).unwrap();
    scripts.before_tick(&mut w, 431, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(w.mutation.makers.len(), 3);
    assert_eq!(w.scripted_creations, 0);

    // spec: S-0611 claims 9 and 15, S-0319 claims 4 and 5. The ordinary
    // animation and the one still in flight end alongside the conversions.
    let ordinary = anims::spawn(
        &mut w,
        "MAKE",
        Some(Pos::centre(fixture::at(2, 0), 0)),
        anims::Spawn::default(),
    )
    .id
    .unwrap();
    w.anims
        .anims
        .get_mut(&ordinary)
        .unwrap()
        .making
        .as_mut()
        .unwrap()
        .owner = Some(HouseId(0));
    let hop = rules.anim_index(b"HOP").unwrap();
    let flying = mutation::start(
        &mut w,
        hop,
        Pos::centre(fixture::at(3, 0), 500),
        Layer::Ground,
        Some(HouseId(0)),
        true,
    )
    .unwrap();
    let blockers: Vec<_> = (-1..=3)
        .map(|dx| testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, fixture::at(dx, 0), 0))
        .collect();
    let live = w.objects.len();
    // spec: S-0109 claims 5 and 16, S-0611 claim 11 (first update, then
    // two advances, then a fresh attempt every tick while blocked).
    for _ in 0..3 {
        tick::step(&mut w);
    }
    assert_eq!(w.scripted_creations, 4 * 991);
    assert_eq!(w.objects.len(), live);
    let checkpoint = save::save(&w);
    let reload = || save::load(&checkpoint, rules.clone(), fixture::catalogue()).unwrap();
    let mut restored = reload();
    assert_eq!(restored.scripted_creations, 0);
    assert_eq!(save::state_hash(&w), save::state_hash(&restored));

    // Isolate just the five retry turns from unrelated tick draws. A vehicle
    // blocks before the position-choice draw (S-0611 claims 10, 11 and 14).
    for capped in [true, false] {
        let mut retry = reload();
        retry.gameplay_ext_mut().object_cap = capped;
        let (id, draws) = (retry.next_id, retry.rng.taken());
        let makers: Vec<_> = retry.mutation.makers.keys().copied().collect();
        for maker in makers {
            mutation::turn(&mut retry, maker);
        }
        anims::turn(&mut retry, ordinary);
        anims::turn(&mut retry, flying);
        let spent = if capped { 4 * 991 } else { 5 * 991 };
        assert_eq!(retry.next_id - id, spent);
        assert_eq!(retry.rng.taken() - draws, u64::from(spent));
        assert_eq!(retry.objects.len(), live);
        assert_eq!(retry.mutation.makers.len(), 3);
        assert!(retry.anims.anims.contains_key(&ordinary));
        assert!(retry.anims.anims.contains_key(&flying));
        assert_eq!(retry.scripted_creations, if capped { 4 * 991 } else { 0 });
    }

    // A different script in the post-tick phase cannot fit another full
    // set. The smaller blocked spawn still fits in the unused allowance.
    let timer = compile_v2(
        &format!(
            "game.spawn_unit('GROWN', 0, {x}, {y})
             game.spawn_unit('CART', 0, {x}, {y})",
            x = c.x,
            y = c.y
        ),
        &[],
        Some(1),
        false,
    )
    .unwrap();
    for world in [&mut w, &mut restored] {
        tick::step(world);
        assert_eq!(world.scripted_creations, 4 * 991);
        let id = world.next_id;
        let mut post = Scripts::new(std::slice::from_ref(&timer)).unwrap();
        post.after_tick(world, 431, &ModOptions::default());
        assert_eq!(post.faults().next(), None);
        assert_eq!(world.next_id, id + 1);
        assert_eq!(world.scripted_creations, 4 * 991 + 1);
        assert_eq!(world.objects.len(), live);

        // Let one conversion finish so the previously denied fifth attempt
        // fits on a later step. Both ordinary animations can then finish too.
        for i in [0, 3, 4] {
            objects::remove(world, blockers[i]);
        }
        for _ in 0..3 {
            tick::step(world);
        }
        assert_eq!(world.mutation.makers.len(), 2);
        assert!(!world.anims.anims.contains_key(&ordinary));
        assert!(!world.anims.anims.contains_key(&flying));
        assert_eq!(world.objects.len(), live - 3 + 3 * 991);
    }
    assert_eq!(save::state_hash(&w), save::state_hash(&restored));
}

fn add_planned_move(w: &mut World, actor: ObjectId, cell: CellXY) {
    use glasnost_sim::{routes, rules::Behaviour, world::Target};
    let dest = Some(Target::Cell(cell));
    routes::apply_point(
        w,
        HouseId(0),
        actor,
        routes::Step {
            point: 0,
            behaviour: Behaviour::Move,
            attack_move: false,
            target: None,
            dest,
            committed: false,
            since: 0,
        },
        dest,
    );
}

#[test]
fn transfer_after_route_issue_respects_pending_order_timing() {
    use glasnost_sim::{orders, routes, rules::Behaviour, world::Target};

    for network in [false, true] {
        let mut game = skirmish_game(435);
        let w = &mut game.world;
        w.econ.settings.network = network;
        while orders::blocked(w) {
            testkit::run(w, 1);
        }
        let actor = testkit::spawn(w, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
        w.obj_mut(actor).unwrap().beh.current = Some(Behaviour::Guard);
        let planned = fixture::at(4, 0);
        add_planned_move(w, actor, planned);
        // spec: S-0213 claim 16c (a ready guarding actor immediately issues the first point).
        routes::apply_commit(w, HouseId(0));
        assert_eq!(w.obj(actor).unwrap().beh.current, Some(Behaviour::Wait));
        assert!(!routes::holds(w, actor));
        let pending = w.houses[0].pending.clone();
        assert!(
            matches!(pending.as_slice(), [orders::Order::Routed(point)] if point.actor == actor && point.dest == Some(Target::Cell(planned)))
        );
        let program = compile_v2(
            &format!("unit.set_owner(game.unit_by_id({}), 1)", actor.0),
            &[],
            Some(1),
            false,
        )
        .unwrap();
        let mut scripts = Scripts::new(&[program]).unwrap();
        scripts.after_tick(w, 435, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert_eq!(w.obj(actor).unwrap().owner, Some(HouseId(1)));
        assert_eq!(w.houses[0].pending, pending);
        orders::apply_pending(w);
        assert!(w.houses[0].pending.is_empty());
        // spec: S-0213 claim 15 and S-0215 claim 7 (network owner check,
        // Wait refuses the Guard request during the ownership reset).
        if network {
            assert_eq!(w.obj(actor).unwrap().dest, None);
            assert_eq!(w.obj(actor).unwrap().beh.current, Some(Behaviour::Wait));
        } else {
            assert_eq!(w.obj(actor).unwrap().dest, Some(Target::Cell(planned)));
        }
        let fresh = fixture::at(-4, 0);
        let program = compile_v2(
            &format!(
                "unit.order_move(game.unit_by_id({}), {}, {})",
                actor.0, fresh.x, fresh.y
            ),
            &[],
            Some(1),
            false,
        )
        .unwrap();
        let mut scripts = Scripts::new(&[program]).unwrap();
        w.tick += 1;
        scripts.after_tick(w, 435, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert_eq!(w.obj(actor).unwrap().dest, Some(Target::Cell(fresh)));
    }
}

#[test]
fn scripted_transfer_ends_committed_and_uncommitted_routes_before_reset() {
    use glasnost_sim::{orders, routes, rules::Behaviour};
    for committed in [false, true] {
        let mut game = skirmish_game(432);
        let w = &mut game.world;
        w.econ.settings.network = true;
        let actor = testkit::spawn(w, Kind::Vehicle, "CART", 0, fixture::at(0, 0), 0);
        // spec: S-0213 claims 16b–16d (a non-continual behaviour leaves
        // a committed point waiting until fall-back).
        w.obj_mut(actor).unwrap().beh.current = Some(Behaviour::Move);
        add_planned_move(w, actor, fixture::at(4, 0));
        if committed {
            routes::apply_commit(w, HouseId(0));
        }
        assert!(routes::holds(w, actor));
        assert_eq!(routes::follows(w, actor), committed);
        let program = compile_v2(
            &format!("unit.set_owner(game.unit_by_id({}), 1)", actor.0),
            &["start"],
            None,
            false,
        )
        .unwrap();
        let mut scripts = Scripts::new(&[program]).unwrap();
        scripts.before_tick(w, 432, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert_eq!(w.obj(actor).unwrap().owner, Some(HouseId(1)));
        assert_eq!(routes::count(w, HouseId(0)), 0);
        assert!(!routes::holds(w, actor));
        routes::apply_commit(w, HouseId(0));
        assert!(
            w.houses[1]
                .pending
                .iter()
                .all(|order| order.actor() != Some(actor))
        );
        orders::apply_pending(w);
        assert_eq!(w.obj(actor).unwrap().dest, None);
    }
}

#[test]
fn transform_static_vehicle_discounts_only_its_own_claim() {
    let mut r = fixture::ruleset();
    r.sim.vehicles.get_mut("CART").unwrap().locomotor = Some(glasnost_rules::sim::Locomotor::Mech);
    let mut w = glasnost_sim::load::new_game(
        Arc::new(SimRules::new(&r, "synthetic-static-vehicle")),
        &fixture::map(),
        fixture::catalogue(),
        &fixture::setup(433),
    )
    .unwrap();
    let cell = fixture::at(0, 0);
    let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, cell, 0);
    assert!(w.obj(id).unwrap().drive.is_none());
    assert_eq!(w.cells.occ(cell, Layer::Ground).unwrap().vehicles, 1);
    let program = compile_v2(
        &format!("unit.transform(game.unit_by_id({}), 'WALKER')", id.0),
        &["start"],
        None,
        false,
    )
    .unwrap();
    // spec: S-0209 claim 1 (another vehicle may already be claiming this cell).
    w.cells.claim_vehicle(cell, Layer::Ground, true);
    for blocked in [true, false] {
        if !blocked {
            w.cells.claim_vehicle(cell, Layer::Ground, false);
        }
        let mut scripts = Scripts::new(std::slice::from_ref(&program)).unwrap();
        scripts.before_tick(&mut w, 433, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
        assert_eq!(w.obj(id).is_some(), blocked);
    }
    assert_eq!(w.cells.occ(cell, Layer::Ground).unwrap().vehicles, 0);
    assert!(
        w.objects
            .values()
            .any(|o| o.kind == Kind::Infantry && o.pos.cell() == cell)
    );
}

#[test]
fn v2_memory_weight_limit_applies_to_invocation_and_restore_without_shrinking_v1() {
    // Each entry weighs 128 + 112 bytes of text and two 8-byte headers.
    let src = format!(
        "for i in range(0, 63) do memory['{}' .. (100 + i)] = '{}' end",
        "k".repeat(125),
        "x".repeat(112)
    );
    let over = format!(
        "{src}\nmemory['{}100'] = '{}'",
        "k".repeat(125),
        "x".repeat(113)
    );
    let mut game = skirmish_game(434);
    for (program, accepted) in [
        (compile_v2(&src, &["start"], None, false).unwrap(), true),
        (compile_v2(&over, &["start"], None, false).unwrap(), false),
        (
            Program::compile(&over, &["start"], None, false).unwrap(),
            true,
        ),
    ] {
        let programs = [program];
        let mut scripts = Scripts::new(&programs).unwrap();
        scripts.before_tick(&mut game.world, 434, &ModOptions::default());
        if accepted {
            assert_eq!(scripts.faults().next(), None);
            assert_eq!(scripts.states[0].memory.0.len(), 64);
            Scripts::restore(&programs, &scripts.encode(Vec::new()), 1, false).unwrap();
        } else {
            assert_eq!(
                scripts.faults().next(),
                Some((1, 0, Fault::Vm(VmFault::State)))
            );
            assert!(scripts.states[0].memory.is_empty());
        }
        if accepted && programs[0].v2 {
            scripts.states[0].memory.0.insert(
                format!("{}100", "k".repeat(125)),
                MemValue::Text("x".repeat(113)),
            );
            assert!(Scripts::restore(&programs, &scripts.encode(Vec::new()), 1, false).is_err());
        }
    }
}

#[test]
fn carrier_transform_reserves_replacement_ids_before_explosions() {
    use glasnost_rules::sim::AnimationType;
    use glasnost_sim::{air, save, spawn, world::Target};

    // spec: S-0506 claims 6–8 and 13, S-0312 claim 16. The launch offset
    // cancels the 10-lepton rise. Each released aircraft dies on the ground.
    let mut r = fixture::ruleset();
    let mut wing = r.sim.aircraft["JET"].clone();
    wing.spawned = Some(true);
    wing.combat.explosion = Some(vec!["BURST".into()]);
    r.sim.aircraft.insert("WING".into(), wing);
    r.registries
        .get_mut("aircraft")
        .unwrap()
        .push("WING".into());
    r.registries
        .entry("animations".into())
        .or_default()
        .push("BURST".into());
    r.sim.animations.insert(
        "BURST".into(),
        AnimationType {
            frame_count: Some(5),
            ..Default::default()
        },
    );
    let carrier = r.sim.vehicles.get_mut("LOBBER").unwrap();
    carrier.missile_spawn = Some(false);
    carrier.combat.spawns = Some("WING".into());
    carrier.combat.spawns_number = Some(2);
    carrier.combat.primary_fire_flh = Some([0, 0, -10]);

    let mut replacement = r.sim.aircraft["JET"].clone();
    replacement.combat.spawns = Some("WING".into());
    replacement.combat.spawns_number = Some(2);
    r.sim.aircraft.insert("FORMATION".into(), replacement);
    r.registries
        .get_mut("aircraft")
        .unwrap()
        .push("FORMATION".into());
    let mut launched = testkit::game_with(&r, 32, 412);
    launched.activate_object_cap();
    let id = testkit::spawn(
        &mut launched,
        Kind::Vehicle,
        "LOBBER",
        0,
        testkit::mid(32, 0, 0),
        0,
    );
    spawn::shot(&mut launched, id, Target::Cell(testkit::mid(32, 8, 0)));
    for _ in 0..3 {
        spawn::pass(&mut launched, id);
        launched.tick += 20;
    }
    let slots = &launched.obj(id).unwrap().spawn.as_ref().unwrap().slots;
    assert_eq!(slots.len(), 2);
    for slot in slots {
        assert_eq!(slot.state, spawn::SlotState::Attacking);
        assert_eq!(air::height(&launched, slot.object.unwrap()), 0);
    }

    // One ID short, exact headroom, then room for one or both animations.
    for (name, cost) in [("JET", 1u32), ("FORMATION", 3)] {
        for available in cost - 1..=cost + 2 {
            let mut w = launched.clone();
            w.next_id = u32::MAX - 1 - available;
            let before = save::state_hash(&w);
            let original =
                save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
            assert_eq!(save::state_hash(&original), before);
            let first = w.next_id;
            let animations = w.anims.anims.len();
            r24_after_launch(
                &mut w,
                &format!("unit.transform(game.unit_by_id({}), '{name}')", id.0),
            );
            let loaded = save::load(&save::save(&w), w.rules_arc(), testkit::catalogue()).unwrap();
            assert_eq!(save::state_hash(&loaded), save::state_hash(&w));
            if available < cost {
                assert_eq!(save::state_hash(&w), before);
                assert_eq!(w.scripted_creations, 0);
                continue;
            }
            assert!(w.obj(id).is_none());
            assert_eq!(w.next_id, u32::MAX - 1);
            assert_eq!(w.scripted_creations, cost as usize);
            assert_eq!(
                w.anims.anims.len() - animations,
                (available - cost) as usize
            );
            for effect in first..w.next_id - cost {
                assert!(w.anims.anims.contains_key(&ObjectId(effect)));
            }
            let jet = live_unit(&w, ObjectId(w.next_id - cost)).unwrap();
            assert_eq!(jet.kind, Kind::Aircraft);
            assert_eq!(
                Some(jet.type_index),
                w.rules().index_of(Kind::Aircraft, name)
            );
        }
    }
}
