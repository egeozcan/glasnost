//! Integration tests for deterministic campaign missions (`#631`):
//! - `game.options` + `game.mission` metatable coexistence and memory alias rejection
//! - `RecordKind::Transmission` tick-0 (`start`) vs `after_tick` aging and restore checks
//! - Compact `GMCP` checkpoints: rejection by full readers (0 orders & consumed
//!   ineffective surrender), same-tick splits, duplicate/moved/swapped surrender checks
//! - Controller fault + simultaneous victory, `override_victory` all-humans-lost guard
//! - Strict `Game::run_mission_replay` and non-mission byte/hash stability

use std::sync::Arc;

use glasnost_ai::fixture;
use glasnost_ai::game::{Game, MISSION_TAG, MissionOutcome};
use glasnost_ai::gameplay::{Fault, Program, ProgramOptions, VmFault};
use glasnost_sim::econ::setup::{HouseValues, Player, Settings, skirmish};
use glasnost_sim::econ::{stats, victory};
use glasnost_sim::mission::{
    MissionForce, MissionForceKind, MissionForceOwner, MissionHouse, MissionHouseRole, MissionKey,
    MissionOpening, MissionRuntimeMeta, MissionWaypoint, MissionZone, shared_inputs_digest,
};
use glasnost_sim::mod_hud::{self, ObjectiveStatus};
use glasnost_sim::mod_options::{Entry, ModOptions, Value};
use glasnost_sim::orders::{self, Order};
use glasnost_sim::save::{self, Replay};
use glasnost_sim::tick::ticks_run;
use glasnost_sim::world::{GameSetup, HouseId};

// nocite: design #631 synthetic test seed
const SEED: u32 = 631;

fn sample_key(id: &str) -> MissionKey {
    MissionKey {
        owner_id: "campaign-pack".into(),
        owner_version: "1.0.0".into(),
        owner_zip_sha256: [0x11; 32],
        mission_id: id.into(),
        map_name: "Harbor".into(),
        map_sha256: [0x22; 32],
        shared_inputs_digest: shared_inputs_digest(&[[0x11; 32]]),
    }
}

fn solo_opening() -> MissionOpening {
    MissionOpening {
        houses: vec![
            MissionHouse {
                id: "crew".into(),
                role: MissionHouseRole::Human,
                country: "Alphaland".into(),
                team: 1,
                start: 0,
                credits: 600,
            },
            MissionHouse {
                id: "guard".into(),
                role: MissionHouseRole::Ai,
                country: "Betaland".into(),
                team: 2,
                start: 1,
                credits: 400,
            },
        ],
        forces: vec![
            MissionForce {
                kind: MissionForceKind::Building,
                rule_id: "YARD".into(),
                owner: MissionForceOwner::House(0),
                cell: fixture::at(-10, 0),
                facing: 0,
            },
            MissionForce {
                kind: MissionForceKind::Unit,
                rule_id: "WALKER".into(),
                owner: MissionForceOwner::House(0),
                cell: fixture::at(-6, 0),
                facing: 64,
            },
            MissionForce {
                kind: MissionForceKind::Building,
                rule_id: "YARD".into(),
                owner: MissionForceOwner::House(1),
                cell: fixture::at(10, 0),
                facing: 0,
            },
            MissionForce {
                kind: MissionForceKind::Unit,
                rule_id: "WALKER".into(),
                owner: MissionForceOwner::House(1),
                cell: fixture::at(6, 0),
                facing: 192,
            },
        ],
        waypoints: vec![MissionWaypoint {
            id: "entry".into(),
            cell: fixture::at(0, 0),
        }],
        zones: vec![MissionZone {
            id: "drop".into(),
            x1: fixture::at(-2, -2).x,
            y1: fixture::at(-2, -2).y,
            x2: fixture::at(2, 2).x,
            y2: fixture::at(2, 2).y,
        }],
    }
}

fn solo_setup(rules: &glasnost_sim::rules::SimRules) -> GameSetup {
    let players = [
        Player {
            name: "crew".into(),
            country: "Alphaland".into(),
            start: Some(0),
            ai: false,
            values: HouseValues {
                team: Some(1),
                colour: Some(0),
                ..Default::default()
            },
        },
        Player {
            name: "guard".into(),
            country: "Betaland".into(),
            start: Some(1),
            ai: true,
            values: HouseValues {
                team: Some(2),
                colour: Some(1),
                ..Default::default()
            },
        },
    ];
    let mut s = skirmish(
        rules,
        &players,
        Settings {
            credits: Some(0),
            short_game: Some(false),
            crates: Some(false),
            ..Default::default()
        },
        0,
        SEED,
    );
    s.bases = false;
    s
}

fn coop_map() -> glasnost_map::Map {
    let mut m = fixture::map();
    let s2 = fixture::at(0, -10);
    m.waypoints.insert(2, (s2.x as i16, s2.y as i16));
    m
}

fn coop_opening() -> MissionOpening {
    MissionOpening {
        houses: vec![
            MissionHouse {
                id: "alpha".into(),
                role: MissionHouseRole::Human,
                country: "Alphaland".into(),
                team: 1,
                start: 0,
                credits: 500,
            },
            MissionHouse {
                id: "bravo".into(),
                role: MissionHouseRole::Human,
                country: "Alphaland".into(),
                team: 1,
                start: 1,
                credits: 500,
            },
            MissionHouse {
                id: "enemy".into(),
                role: MissionHouseRole::Ai,
                country: "Betaland".into(),
                team: 2,
                start: 2,
                credits: 500,
            },
        ],
        forces: vec![
            MissionForce {
                kind: MissionForceKind::Unit,
                rule_id: "WALKER".into(),
                owner: MissionForceOwner::House(0),
                cell: fixture::at(-10, 0),
                facing: 0,
            },
            MissionForce {
                kind: MissionForceKind::Unit,
                rule_id: "WALKER".into(),
                owner: MissionForceOwner::House(1),
                cell: fixture::at(10, 0),
                facing: 0,
            },
            MissionForce {
                kind: MissionForceKind::Unit,
                rule_id: "WALKER".into(),
                owner: MissionForceOwner::House(2),
                cell: fixture::at(0, -10),
                facing: 0,
            },
        ],
        waypoints: vec![],
        zones: vec![],
    }
}

fn coop_setup(rules: &glasnost_sim::rules::SimRules) -> GameSetup {
    let players = [
        Player {
            name: "alpha".into(),
            country: "Alphaland".into(),
            start: Some(0),
            ai: false,
            values: HouseValues {
                team: Some(1),
                colour: Some(0),
                ..Default::default()
            },
        },
        Player {
            name: "bravo".into(),
            country: "Alphaland".into(),
            start: Some(1),
            ai: false,
            values: HouseValues {
                team: Some(1),
                colour: Some(1),
                ..Default::default()
            },
        },
        Player {
            name: "enemy".into(),
            country: "Betaland".into(),
            start: Some(2),
            ai: true,
            values: HouseValues {
                team: Some(2),
                colour: Some(2),
                ..Default::default()
            },
        },
    ];
    let mut s = skirmish(
        rules,
        &players,
        Settings {
            credits: Some(0),
            short_game: Some(false),
            crates: Some(false),
            network: true,
            ..Default::default()
        },
        0,
        SEED,
    );
    s.bases = false;
    s
}

fn sample_options() -> ModOptions {
    ModOptions::new(vec![
        Entry {
            mod_id: "campaign-pack".into(),
            key: "difficulty".into(),
            value: Value::Enum("hard".into()),
        },
        Entry {
            mod_id: "campaign-pack".into(),
            key: "waves".into(),
            value: Value::Int(3),
        },
    ])
    .unwrap()
}

fn compile_controller(
    source: &str,
    events: &[&str],
    every: Option<u32>,
    override_victory: bool,
    meta: &MissionRuntimeMeta,
) -> Program {
    let base = Program::compile_with(
        source,
        events,
        every,
        false,
        ProgramOptions {
            api_version: Some(2),
            hud: true,
            override_victory,
            ..Default::default()
        },
    )
    .unwrap();
    let bound = base.bind_mission(meta).unwrap();
    assert_ne!(base.digest(), bound.digest());
    bound
}

#[test]
fn options_and_mission_metatable_coexist_and_memory_aliases_fault() {
    let rules = fixture::rules();
    let map = fixture::map();
    let key = sample_key("bay_01");
    let opening = solo_opening();
    let meta = MissionRuntimeMeta::from_opening(
        key.clone(),
        &opening,
        vec!["rescue".into()],
        vec!["intro".into()],
    )
    .unwrap();

    // Both game.options and game.mission work simultaneously.
    let ok_src = r#"
        if game.tick == 0 then
            if game.options.waves ~= 3 or game.options.difficulty ~= "hard" then
                error("bad options")
            end
            if game.mission.id ~= "bay_01" then error("bad mission id") end
            if game.mission.houses.crew ~= 0 or game.mission.houses.guard ~= 1 then
                error("bad houses")
            end
            local wp = game.mission.waypoints.entry
            local z = game.mission.zones.drop
            if wp.x < z.x1 or wp.x > z.x2 or wp.y < z.y1 or wp.y > z.y2 then
                error("bad geometry")
            end
            game.mission.objective("rescue", "active")
            game.mission.transmit("intro", 5)
            memory.checked = true
        end
    "#;
    let ctrl = compile_controller(ok_src, &["start"], None, false, &meta);
    let mut g = Game::new_mission(
        Arc::clone(&rules),
        &map,
        "Harbor",
        fixture::catalogue(),
        solo_setup(&rules),
        key.clone(),
        &opening,
        sample_options(),
        None,
        &[],
        &ctrl,
    )
    .unwrap();
    assert!(g.replay().rules_hash.contains(MISSION_TAG));
    g.step();
    assert!(!g.mission_controller_faulted());
    assert_eq!(mod_hud::transmission(&g.world, 0).unwrap().id, "intro");

    // Write protection diagnostics for both options and mission (including nested tables).
    let write_cases = [
        ("game.options = {}", "options are read-only"),
        ("game.options.waves = 9", "options are read-only"),
        ("game.mission = {}", "mission is read-only"),
        ("game.mission.id = 'x'", "mission is read-only"),
        ("game.mission.houses.crew = 9", "mission is read-only"),
        ("game.mission.waypoints.entry.x = 0", "mission is read-only"),
        ("game.mission.zones.drop.x1 = 0", "mission is read-only"),
    ];
    for (stmt, expected_diag) in write_cases {
        let ctrl = compile_controller(stmt, &["start"], None, false, &meta);
        let mut g = Game::new_mission(
            Arc::clone(&rules),
            &map,
            "Harbor",
            fixture::catalogue(),
            solo_setup(&rules),
            key.clone(),
            &opening,
            sample_options(),
            None,
            &[],
            &ctrl,
        )
        .unwrap();
        g.step();
        assert!(
            g.mission_controller_faulted(),
            "expected fault for `{stmt}`"
        );
        assert_eq!(g.gameplay_fault_detail(1), Some(expected_diag), "{stmt}");
    }

    // Aliasing any game.mission proxy or nested proxy table into memory must fault with VmFault::State.
    let alias_cases = [
        "memory.x = game.mission",
        "memory.x = game.mission.houses",
        "memory.x = game.mission.waypoints",
        "memory.x = game.mission.waypoints.entry",
        "memory.x = game.mission.zones",
        "memory.x = game.mission.zones.drop",
    ];
    for stmt in alias_cases {
        let ctrl = compile_controller(stmt, &["start"], None, false, &meta);
        let mut g = Game::new_mission(
            Arc::clone(&rules),
            &map,
            "Harbor",
            fixture::catalogue(),
            solo_setup(&rules),
            key.clone(),
            &opening,
            sample_options(),
            None,
            &[],
            &ctrl,
        )
        .unwrap();
        g.step();
        let faults: Vec<_> = g.gameplay_faults().collect();
        assert_eq!(faults.len(), 1, "{stmt}");
        assert_eq!(faults[0].2, Fault::Vm(VmFault::State), "{stmt}");
    }
}

#[test]
fn transmission_tick0_vs_after_tick_aging_and_save_validation() {
    let rules = fixture::rules();
    let map = fixture::map();
    let key = sample_key("comms_test");
    let opening = solo_opening();
    let meta = MissionRuntimeMeta::from_opening(
        key.clone(),
        &opening,
        vec!["hold".into()],
        vec!["hold".into(), "followup".into()],
    )
    .unwrap();

    let src = r#"
        if game.tick == 0 then
            game.mission.objective("hold", "active")
            game.mission.transmit("hold", 2)
            game.hud.set("extra", { kind = "timer", scope = "public", label = "Wave", ticks = 20 })
        elseif game.tick == 3 then
            game.hud.clear()
            game.mission.transmit("followup", 4)
        end
    "#;
    let ctrl = compile_controller(src, &["start"], Some(1), true, &meta);
    let mut g = Game::new_mission(
        Arc::clone(&rules),
        &map,
        "Harbor",
        fixture::catalogue(),
        solo_setup(&rules),
        key.clone(),
        &opening,
        ModOptions::default(),
        None,
        &[],
        &ctrl,
    )
    .unwrap();

    // Tick 0 save round trip works (object_cap == true allowed for mission at tick 0).
    let save0 = g.save();
    let loaded0 = Game::load_with_all_scripts(
        &save0,
        Arc::clone(&rules),
        fixture::catalogue(),
        None,
        &[],
        std::slice::from_ref(&ctrl),
    )
    .unwrap();
    assert_eq!(loaded0.state_hash(), g.state_hash());

    // Step 1: start-posted transmission keeps remaining == 2 with posted_tick == 0.
    g.step();
    assert_eq!(ticks_run(&g.world), 1);
    let tx1 = mod_hud::transmission(&g.world, 0).unwrap();
    assert_eq!(tx1.id, "hold");
    assert_eq!(tx1.posted_tick, 0);
    assert_eq!(tx1.remaining, 2);
    let loaded1 = Game::load_with_all_scripts(
        &g.save(),
        Arc::clone(&rules),
        fixture::catalogue(),
        None,
        &[],
        std::slice::from_ref(&ctrl),
    )
    .unwrap();
    assert_eq!(loaded1.state_hash(), g.state_hash());

    // Step 2: remaining ages 2 -> 1.
    g.step();
    assert_eq!(mod_hud::transmission(&g.world, 0).unwrap().remaining, 1);

    // Step 3: old transmission expires during step 3, then after_tick clears generic HUD
    // (preserving reserved objective) and posts "followup" with posted_tick == 3.
    g.step();
    assert_eq!(ticks_run(&g.world), 3);
    let tx3 = mod_hud::transmission(&g.world, 0).unwrap();
    assert_eq!(tx3.id, "followup");
    assert_eq!(tx3.posted_tick, 3);
    assert_eq!(tx3.remaining, 4);
    assert_eq!(mod_hud::objectives(&g.world).count(), 1);
    assert_eq!(g.world.mod_hud.as_ref().unwrap().records.len(), 2);

    // Step 4: after_tick transmission ages 4 -> 3 and save round trip passes.
    g.step();
    assert_eq!(mod_hud::transmission(&g.world, 0).unwrap().remaining, 3);
    let loaded4 = Game::load_with_all_scripts(
        &g.save(),
        Arc::clone(&rules),
        fixture::catalogue(),
        None,
        &[],
        std::slice::from_ref(&ctrl),
    )
    .unwrap();
    assert_eq!(loaded4.state_hash(), g.state_hash());

    // Step 4 replay matches exactly.
    let replayed = Game::run_mission_replay(
        g.replay(),
        Arc::clone(&rules),
        &map,
        fixture::catalogue(),
        key,
        &opening,
        None,
        &[],
        &ctrl,
        |_| {},
    )
    .unwrap();
    assert_eq!(replayed.state_hash(), g.state_hash());
}

#[test]
fn compact_gmcp_checkpoints_reject_full_readers_and_surrender_tampering() {
    let rules = fixture::rules();
    let map = coop_map();
    let key = sample_key("coop_cp");
    let opening = coop_opening();
    let meta =
        MissionRuntimeMeta::from_opening(key.clone(), &opening, vec!["survive".into()], vec![])
            .unwrap();

    // Script declares both humans winners at tick 8 even if one surrendered earlier!
    let src = r#"
        if game.tick == 0 then
            game.mission.objective("survive", "active")
        elseif game.tick == 8 then
            game.mission.objective("survive", "complete")
            game.declare_winner({0, 1})
        end
    "#;
    let ctrl = compile_controller(src, &["start"], Some(1), true, &meta);
    let opening_game = Game::new_mission(
        Arc::clone(&rules),
        &map,
        "Harbor",
        fixture::catalogue(),
        coop_setup(&rules),
        key.clone(),
        &opening,
        ModOptions::default(),
        None,
        &[],
        &ctrl,
    )
    .unwrap();

    // Even at 0 orders, GMCP compact checkpoint MUST be rejected by all full-save readers.
    let cp0 = opening_game.checkpoint();
    assert_eq!(&cp0[..4], b"GMCP");
    assert!(Game::load(&cp0, Arc::clone(&rules), fixture::catalogue()).is_err());
    assert!(
        Game::load_with_all_scripts_for_mode(
            &cp0,
            Arc::clone(&rules),
            fixture::catalogue(),
            None,
            &[],
            std::slice::from_ref(&ctrl),
            true,
        )
        .is_err()
    );
    assert!(opening_game.restore_snapshot(&cp0).is_err());
    let back0 = opening_game
        .restore_checkpoint(&cp0, opening_game.replay(), 0)
        .unwrap();
    assert_eq!(back0.state_hash(), opening_game.state_hash());

    let mut g = opening_game;
    while orders::blocked(&g.world) {
        g.step();
    }

    // Issue two orders on the same tick (one surrender by human 0, one cheer) and take a
    // mid-tick split checkpoint between them!
    assert!(g.issue(HouseId(0), Order::Surrender));
    let cp_mid = g.checkpoint();
    let mid_count = g.replay().orders.len();
    let mid_hash = g.state_hash();
    assert_eq!(g.mission_surrender_mask(), Some(0b01));

    // Second duplicate surrender by human 0 on the same tick keeps mask == 0b01 but changes digest!
    let digest_after_one = g.mission_surrender_digest().unwrap();
    assert!(g.issue(HouseId(0), Order::Surrender));
    assert_eq!(g.mission_surrender_mask(), Some(0b01));
    assert_ne!(g.mission_surrender_digest().unwrap(), digest_after_one);
    g.step();

    // Advance until script declares both humans winners at tick 8 (finishes on tick 9).
    while g.outcome().is_none() {
        g.step();
    }
    assert!(g.world.econ.end.finished);
    // Finalized scores are present after terminal step_inner.
    assert!(stats::of(&g.world, HouseId(0)).shown.is_some());
    assert!(stats::of(&g.world, HouseId(1)).shown.is_some());
    // Despite verdict Win for both humans, human 0 surrendered -> mission_succeeded() == Some(false)!
    assert_eq!(
        victory::verdict(&g.world, HouseId(0)),
        Some(victory::Verdict::Win)
    );
    assert_eq!(
        victory::verdict(&g.world, HouseId(1)),
        Some(victory::Verdict::Win)
    );
    assert_eq!(g.mission_succeeded(), Some(false));
    assert_eq!(g.mission_outcome_summary(), Some(MissionOutcome::Failure));

    // Terminal checkpoint with consumed surrenders is rejected by full-save readers.
    let cp_end = g.checkpoint();
    assert_eq!(&cp_end[..4], b"GMCP");
    assert!(g.restore_snapshot(&cp_end).is_err());

    // Valid compact restores (both mid-tick split and terminal) match exact hashes.
    let restored_mid = g
        .restore_checkpoint(&cp_mid, g.replay(), mid_count)
        .unwrap();
    assert_eq!(restored_mid.state_hash(), mid_hash);
    let restored_end = g
        .restore_checkpoint(&cp_end, g.replay(), g.replay().orders.len())
        .unwrap();
    assert_eq!(restored_end.state_hash(), g.state_hash());

    // Tampering with surrender history MUST fail compact restore:
    // 1. Delete the second duplicate surrender (replacing with Cheer to keep count equal).
    let mut dup_removed: Replay = g.replay().clone();
    dup_removed.orders[1].2 = Order::Cheer;
    assert!(
        g.restore_checkpoint(&cp_end, &dup_removed, dup_removed.orders.len())
            .is_err()
    );

    // 2. Relocate the second surrender to a different tick.
    let mut moved: Replay = g.replay().clone();
    moved.orders[1].0 += 1;
    assert!(
        g.restore_checkpoint(&cp_end, &moved, moved.orders.len())
            .is_err()
    );

    // 3. Swap human 0 surrender to human 1.
    let mut swapped: Replay = g.replay().clone();
    swapped.orders[1].1 = HouseId(1);
    assert!(
        g.restore_checkpoint(&cp_end, &swapped, swapped.orders.len())
            .is_err()
    );

    // 4. Wrong prefix count.
    assert!(
        g.restore_checkpoint(&cp_mid, g.replay(), mid_count + 1)
            .is_err()
    );

    // Full save round trip succeeds and preserves exact hash & mission outcome.
    let full = g.save();
    let loaded = Game::load_with_all_scripts_for_mode(
        &full,
        Arc::clone(&rules),
        fixture::catalogue(),
        None,
        &[],
        std::slice::from_ref(&ctrl),
        true,
    )
    .unwrap();
    assert_eq!(loaded.state_hash(), g.state_hash());
    assert_eq!(loaded.mission_succeeded(), Some(false));

    // Strict mission replay matches exact final hash.
    let replayed = Game::run_mission_replay(
        g.replay(),
        Arc::clone(&rules),
        &map,
        fixture::catalogue(),
        key,
        &opening,
        None,
        &[],
        &ctrl,
        |_| {},
    )
    .unwrap();
    assert_eq!(replayed.state_hash(), g.state_hash());
    assert_eq!(replayed.mission_succeeded(), Some(false));
}

#[test]
fn controller_fault_simultaneous_victory_and_override_all_humans_lost() {
    let rules = fixture::rules();
    let map = fixture::map();
    let key = sample_key("faults");
    let opening = solo_opening();
    let meta = MissionRuntimeMeta::from_opening(key.clone(), &opening, vec!["win".into()], vec![])
        .unwrap();

    // 1. Start batch declares human 0 winner, then after_tick on tick 1 faults -> no success!
    let sim_fault_src = r#"
        if game.tick == 0 then
            game.declare_winner(0)
        else
            error("after_tick fault on final tick")
        end
    "#;
    let ctrl = compile_controller(sim_fault_src, &["start"], Some(1), true, &meta);
    let mut g = Game::new_mission(
        Arc::clone(&rules),
        &map,
        "Harbor",
        fixture::catalogue(),
        solo_setup(&rules),
        key.clone(),
        &opening,
        ModOptions::default(),
        None,
        &[],
        &ctrl,
    )
    .unwrap();
    g.step();
    assert!(g.world.econ.end.finished);
    assert_eq!(ticks_run(&g.world), 1);
    assert_eq!(
        victory::verdict(&g.world, HouseId(0)),
        Some(victory::Verdict::Win)
    );
    assert!(g.mission_controller_faulted());
    assert_eq!(g.mission_succeeded(), Some(false));
    assert_eq!(g.mission_outcome_summary(), Some(MissionOutcome::Failure));

    // 2. Start batch faults directly -> finishes cleanly at ticks_run == 1 with Draw.
    let start_fault_ctrl = compile_controller("error('start boom')", &["start"], None, true, &meta);
    let mut g2 = Game::new_mission(
        Arc::clone(&rules),
        &map,
        "Harbor",
        fixture::catalogue(),
        solo_setup(&rules),
        key.clone(),
        &opening,
        ModOptions::default(),
        None,
        &[],
        &start_fault_ctrl,
    )
    .unwrap();
    g2.step();
    assert!(g2.world.econ.end.finished);
    assert_eq!(ticks_run(&g2.world), 1);
    assert!(g2.mission_controller_faulted());
    assert_eq!(g2.mission_succeeded(), Some(false));
    assert_eq!(g2.mission_outcome_summary(), Some(MissionOutcome::Draw));

    // 3. Under override_victory, when the sole human surrenders, the match terminates
    // deterministically instead of hanging indefinitely.
    let idle_override = compile_controller(
        "if game.tick == 0 then game.mission.objective('win', 'active') end",
        &["start"],
        None,
        true,
        &meta,
    );
    let mut g3 = Game::new_mission(
        Arc::clone(&rules),
        &map,
        "Harbor",
        fixture::catalogue(),
        solo_setup(&rules),
        key.clone(),
        &opening,
        ModOptions::default(),
        None,
        &[],
        &idle_override,
    )
    .unwrap();
    while orders::blocked(&g3.world) {
        g3.step();
    }
    assert!(g3.issue(HouseId(0), Order::Surrender));
    for _ in 0..5 {
        if g3.outcome().is_some() {
            break;
        }
        g3.step();
    }
    assert!(
        g3.outcome().is_some(),
        "override mission must end when all humans lose"
    );
    assert_eq!(g3.mission_succeeded(), Some(false));

    // 4. Clean mission victory yields MissionOutcome::Success and mission_succeeded() == Some(true).
    let win_ctrl = compile_controller(
        "if game.tick == 0 then game.mission.objective('win', 'complete'); game.declare_winner(0) end",
        &["start"],
        None,
        true,
        &meta,
    );
    let mut g4 = Game::new_mission(
        Arc::clone(&rules),
        &map,
        "Harbor",
        fixture::catalogue(),
        solo_setup(&rules),
        key,
        &opening,
        ModOptions::default(),
        None,
        &[],
        &win_ctrl,
    )
    .unwrap();
    g4.step();
    assert!(g4.outcome().is_some());
    assert_eq!(g4.mission_succeeded(), Some(true));
    assert_eq!(g4.mission_outcome_summary(), Some(MissionOutcome::Success));
    assert_eq!(
        mod_hud::objectives(&g4.world).next().unwrap().2.status,
        ObjectiveStatus::Complete
    );
}

#[test]
fn non_mission_bytes_checkpoints_and_hashes_stay_stable() {
    let rules = fixture::rules();
    let map = fixture::map();
    let mut g = Game::new(
        Arc::clone(&rules),
        &map,
        "synthetic",
        fixture::catalogue(),
        fixture::setup(5),
    )
    .unwrap();
    for _ in 0..10 {
        g.step();
    }
    assert!(g.mission_key().is_none());
    assert!(g.mission_succeeded().is_none());
    assert!(!g.replay().rules_hash.contains(MISSION_TAG));
    let cp = g.checkpoint();
    assert_ne!(&cp[..4], b"GMCP");
    let (version, _) = postcard::take_from_bytes::<u32>(&g.save()).unwrap();
    assert_eq!(version, glasnost_ai::game::GAME_FORMAT_VERSION);
    let (rver, _) = postcard::take_from_bytes::<u32>(&g.replay().to_bytes()).unwrap();
    assert_eq!(rver, save::FORMAT_VERSION);
    let back = Game::load(&g.save(), Arc::clone(&rules), fixture::catalogue()).unwrap();
    assert_eq!(back.state_hash(), g.state_hash());
}
