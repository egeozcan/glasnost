//! Original scenarios for the gameplay API. See also the native/wasm gate.
use super::*;
use crate::{fixture, game::Game};
use glasnost_sim::combat::{
    damage::{self, Hit},
    weapon,
};
use glasnost_sim::gameplay::{Change, live_unit, percent};
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, ObjectId};
use glasnost_sim::{econ, testkit};

fn game() -> Game {
    // nocite: synthetic skirmish seed
    Game::new(
        fixture::rules(),
        &fixture::map(),
        "duel",
        fixture::catalogue(),
        fixture::setup(193),
    )
    .unwrap()
}

fn program(script: &str) -> Program {
    Program::compile(script, &["start"], None, true).unwrap()
}

// Synthetic match inputs shared across program versions and package owners.
fn match_options() -> ModOptions {
    use glasnost_sim::mod_options::{Entry, Value};
    ModOptions::new(vec![
        Entry {
            mod_id: "companion".into(),
            key: "weather".into(),
            value: Value::Enum("dry-2".into()),
        },
        Entry {
            mod_id: "mode".into(),
            key: "offset".into(),
            value: Value::Int(i32::MIN),
        },
        Entry {
            mod_id: "mode".into(),
            key: "waves".into(),
            value: Value::Bool(false),
        },
    ])
    .unwrap()
}

#[test]
fn match_options_reach_start_timers_restore_and_replay_in_both_apis() {
    let programs = [ProgramOptions::default(), ProgramOptions::v2()].map(|api| {
        Program::compile_with(
            r#"
            local o = game.options
            if game.api_version == 2 then
                game.cell(0, 0)
                memory.roll = game.rand()
            end
            if o ~= game.options or o.waves ~= false or o.offset ~= -2147483648
                or o.weather ~= "dry-2" or o.missing ~= nil or o.companion ~= nil
                or game.scratch or rawset or getmetatable or setmetatable or debug
                or guard_options_field or reject_option_write then missing() end
            game.scratch = o.offset
            if game.scratch ~= -2147483648 then missing() end
            memory.sum = (memory.sum or 0) + o.offset
            game.notify(o.weather)
            "#,
            &["start"],
            Some(1),
            false,
            api,
        )
        .unwrap()
    });
    let mut g = game();
    g.set_mod_options(match_options()).unwrap();
    g.set_gameplay_scripts(&programs).unwrap();
    g.step();
    assert_eq!(g.gameplay_faults().next(), None);
    assert_eq!(g.gameplay_activations(), [2, 2]);
    assert_eq!(g.gameplay_notices(), ["dry-2"; 4]);
    let mut resumed = load(&g.save(), &programs).unwrap();
    g.step();
    resumed.step();
    assert_eq!(resumed.gameplay_faults().next(), None);
    assert_eq!(resumed.gameplay_notices(), ["dry-2"; 2]);
    assert_eq!(resumed.save_and_state_hash(), g.save_and_state_hash());
    let replayed = Game::run_replay_with_scripts(
        g.replay(),
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        None,
        &programs,
        |_| {},
    )
    .unwrap();
    assert_eq!(replayed.state_hash(), g.state_hash());
    assert_eq!(replayed.gameplay_activations(), [3, 3]);
}

#[test]
fn event_only_batches_read_options_without_advancing_the_rng() {
    let programs = [ProgramOptions::default(), ProgramOptions::v2()].map(|api| {
        Program::compile_with(
            "memory.id = game.options.weather",
            &["damaged"],
            None,
            false,
            api,
        )
        .unwrap()
    });
    let options = match_options();
    let mut scripts = Scripts::new(&programs).unwrap();
    let mut w = testkit::combat_game(193);
    let id = cart(&w);
    scripts.before_tick(&mut w, 193, &options);
    hit(&mut w, id, None, 1);
    w.tick += 1;
    scripts.after_tick(&mut w, 193, &options);
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.activations(), [1, 1]);
    for state in &scripts.states {
        assert_eq!(state.memory.0["id"], MemValue::Text("dry-2".into()));
    }
    assert!(!scripts.has_ext_state());
}

#[test]
fn option_writes_and_persisted_aliases_abort_only_the_offending_batch() {
    let options = match_options();
    for api in [ProgramOptions::default(), ProgramOptions::v2()] {
        for action in [
            "o.waves = true",
            "o.offset = nil",
            "o.extra = 1",
            "game.options = {}",
            "local g = game; g['opt' .. 'ions'] = nil",
            "memory.alias = o",
            "memory.alias = {nested = {o}}",
        ] {
            let source = format!(
                "local o = game.options
                 unit.set_health(game.units[1], 1)
                 game.notify('wrong')
                 memory.x = 2
                 if game.rand then game.rand() end
                 {action}"
            );
            let mut scripts = Scripts::new(&[
                Program::compile_with(&source, &["start"], None, true, api).unwrap(),
                program("game.notify(game.options.weather)"),
            ])
            .unwrap();
            let mut w = testkit::combat_game(193);
            let before = glasnost_sim::save::state_hash(&w);
            scripts.before_tick(&mut w, 193, &options);
            let fault = scripts.faults().next();
            if action.starts_with("memory") {
                assert_eq!(fault, Some((1, 0, Fault::Vm(VmFault::State))), "{action}");
            } else {
                assert!(
                    matches!(fault, Some((1, 0, Fault::Vm(VmFault::Runtime(_))))),
                    "{action}: {fault:?}"
                );
                assert_eq!(scripts.fault_detail(1), Some("options are read-only"));
            }
            assert!(scripts.states[0].memory.is_empty());
            assert!(!scripts.has_ext_state());
            assert_eq!(scripts.notices, ["dry-2"]);
            assert_eq!(glasnost_sim::save::state_hash(&w), before);
        }
    }
}

#[test]
fn empty_options_preserve_the_ordinary_absent_game_field() {
    let programs = [ProgramOptions::default(), ProgramOptions::v2()].map(|api| {
        Program::compile_with(
            "if game.options ~= nil then missing() end
             game.options = { custom = true }
             if not game.options.custom then missing() end",
            &["start"],
            None,
            false,
            api,
        )
        .unwrap()
    });
    let mut scripts = Scripts::new(&programs).unwrap();
    scripts.before_tick(&mut testkit::combat_game(193), 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.activations(), [1, 1]);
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

fn cart(w: &World) -> ObjectId {
    w.objects
        .values()
        .find(|o| o.kind == Kind::Vehicle && o.type_index == 0)
        .unwrap()
        .id
}

#[test]
fn subscriptions_and_compiler_are_strict() {
    for (events, every) in [
        (vec![], None),
        (vec!["timer"], None),
        (vec!["damaged", "damaged"], None),
        (vec!["start", "start"], None),
        (vec!["start"], Some(0)),
        (vec![], Some(1_000_001)),
    ] {
        assert!(Program::compile("", &events, every, false).is_err());
    }
    for source in ["x=2/3", "x=2.1", "x=0x22", "function ("] {
        assert!(Program::compile(source, &["start"], None, false).is_err());
    }
    assert!(Program::compile("missing()", &[], Some(1), false).is_ok());
}

// spec: S-0301 claims 1, 10 and 11, S-0311 claim 1.
#[test]
fn roster_and_event_handles_expose_current_combat_state_without_granting_writes() {
    let mut w = testkit::combat_game(193);
    let id = cart(&w);
    let other = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, testkit::cell(0, 0), 0);
    let mode = w.rules().mode;
    let combat = &mut w.obj_mut(id).unwrap().combat;
    combat.ammo = -1;
    combat.experience = glasnost_num::F32::ZERO;
    let mut scripts = Scripts::new(&[
        program(&format!(
            r#"
            for _, u in ipairs(game.units) do
                if u.id == {} then
                    if u.rank ~= "rookie" or u.ammo ~= -1 or u.reload_left ~= nil
                        or u.rearm_until ~= 0 then missing() end
                    u.rank = "elite"
                    u.ammo = 8
                    u.reload_left = 9
                    u.rearm_until = 10
                    memory.saw_unit = true
                end
            end
            "#,
            id.0
        )),
        Program::compile(
            r#"
            local e = game.events[1]
            local u, a = e.unit, e.attacker
            if game.units or u.rank ~= "veteran" or u.ammo ~= 0
                or u.reload_left ~= 7 or u.rearm_until ~= 15 then missing() end
            if a.rank ~= "elite" or a.ammo ~= 3 or a.reload_left ~= 0
                or a.rearm_until ~= 1 then missing() end
            memory.saw_hit = true
            "#,
            &["damaged"],
            None,
            false,
        )
        .unwrap(),
    ])
    .unwrap();
    let before = glasnost_sim::save::state_hash(&w);
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.states[0].memory.0["saw_unit"], MemValue::Bool(true));
    assert_eq!(glasnost_sim::save::state_hash(&w), before);

    // Sample existing handles at dispatch, even if fields changed since the hit.
    hit(&mut w, id, Some(other), 1);
    for (unit, rank, ammo, reload, rearm) in [(id, 1, 0, 7, 15), (other, 2, 3, 0, 1)] {
        let c = &mut w.obj_mut(unit).unwrap().combat;
        c.experience = glasnost_num::F64::from_i64(rank, mode).to_f32(mode);
        c.ammo = ammo;
        c.reload_left = Some(reload);
        c.rearm_until = rearm;
    }
    w.tick = 2;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.states[1].memory.0["saw_hit"], MemValue::Bool(true));
}

// spec: S-0302 F1 and F2, S-0520 claims 19–20, S-0207 F2, S-0208.
#[test]
fn a_real_handle_controls_the_unit_even_after_mutating_its_lua_copy() {
    let mut w = testkit::combat_game(193);
    let id = cart(&w);
    let gun = weapon::current_weapon(&w, id).unwrap();
    let shot = damage::shot_damage(&w, id, gun);
    let warhead = w.rules().combat.weapon(gun).warhead.unwrap();
    let unarmoured = damage::hit_estimate(&w, id, 40, warhead, 0);
    let foot = w
        .objects
        .values()
        .find(|o| o.kind == Kind::Infantry)
        .unwrap()
        .id;
    let walk = glasnost_sim::walk::walking_speed(&w, foot);
    let mut scripts = Scripts::new(&[program(
        r#"
        if game.version ~= 1 or game.tick ~= 0 or game.events[1].kind ~= "start" then missing() end
        local first
        for _, u in ipairs(game.units) do
            if u.kind == "infantry" then unit.set_speed(u, 200) end
            if not first and u.name == "CART" then first = u end
        end
        memory.id = first.id
        first.id = -1
        first.health = 0
        unit.set_health(first, 1)
        unit.repair(first, 77)
        unit.set_armour(first, 200)
        unit.set_firepower(first, 200)
        game.notify("Boost ready")
    "#,
    )])
    .unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.notices, ["Boost ready"]);
    assert_eq!(
        scripts.states[0].memory.0["id"],
        MemValue::Int(i64::from(id.0))
    );
    assert_eq!(w.obj(id).unwrap().health, 78);
    assert!(shot > 0 && walk > 0);
    assert_eq!(damage::shot_damage(&w, id, gun), 2 * shot);
    assert_eq!(glasnost_sim::walk::walking_speed(&w, foot), 2 * walk);
    let armoured = damage::hit_estimate(&w, id, 40, warhead, 0);
    assert!(armoured > 0 && armoured < unarmoured);
    damage::apply(
        &mut w,
        id,
        Hit {
            amount: 40,
            warhead: Some(warhead),
            distance: 0,
            attacker: None,
            house: None,
            ignore_defences: false,
            no_escape: false,
        },
    );
    assert_eq!(w.obj(id).unwrap().health, 78 - armoured);
    Change::Repair(i32::MAX).apply(&mut w, id);
    assert_eq!(w.obj(id).unwrap().health, damage::strength(&w, id));
}

// spec: S-0302, S-0312 and S-0414. Exercise actual simulation hooks and
// drain the presentation list separately before dispatch.
#[test]
fn entry_capture_and_hits_are_a_single_ordered_batch_with_live_handles() {
    let mut w = testkit::combat_game(193);
    let mut scripts = Scripts::new(&[Program::compile(
        r#"
        if game.units or game.dropped ~= 0 then missing() end
        memory.calls = (memory.calls or 0) + 1
        local names = ""
        for _, e in ipairs(game.events) do names = names .. e.kind .. " " end
        memory.names = names
        local a, b, back = game.events[1], game.events[2], game.events[3]
        local c, d = game.events[4], game.events[5]
        memory.owners = a.owner == 0 and b.previous_owner == 0 and b.owner == 1
            and back.id == a.id and back.previous_owner == 1 and back.owner == 0
        memory.facts = c.unit == nil and c.before - c.health == 7 and c.attacker.id == c.attacker_id
            and d.id == a.id and d.unit == nil and d.name == "BUGGY" and d.health == 0
            and d.unit_kind == "vehicle" and d.before == c.health and d.attacker == c.attacker
        unit.set_firepower(d.attacker, 180)
    "#,
        &["entered", "captured", "damaged", "destroyed"],
        Some(1),
        false,
    )
    .unwrap()])
    .unwrap();
    let source = cart(&w);
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    let id = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, testkit::cell(0, 0), 0);
    w.obj_mut(id).unwrap().owner = Some(HouseId(1));
    econ::events::owner_changed(&mut w, id, Some(HouseId(0)));
    econ::events::owner_changed(&mut w, id, Some(HouseId(1)));
    w.obj_mut(id).unwrap().owner = Some(HouseId(0));
    econ::events::owner_changed(&mut w, id, Some(HouseId(1)));
    hit(&mut w, id, Some(source), 7);
    hit(&mut w, id, Some(source), 500);
    w.effects.clear();
    w.tick = 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert!(w.gameplay_events.is_none());
    assert_eq!(scripts.faults().next(), None);
    let m = &scripts.states[0].memory.0;
    assert_eq!(
        m["names"],
        MemValue::Text("entered captured captured damaged destroyed timer ".into())
    );
    assert_eq!(m["calls"], MemValue::Int(1));
    assert_eq!(scripts.activations(), [1]); // Many events and a timer, one committed batch.
    assert_eq!(m["owners"], MemValue::Bool(true));
    assert_eq!(m["facts"], MemValue::Bool(true));
    assert_eq!(
        percent(w.obj(source).unwrap().combat.firepower_mult, w.rules().mode),
        180
    );
}

#[test]
fn quiet_ticks_and_unsubscribed_events_do_not_invoke_lua() {
    let mut w = testkit::combat_game(193);
    let id = cart(&w);
    let mut scripts =
        Scripts::new(&[Program::compile("missing()", &["damaged"], None, true).unwrap()]).unwrap();
    for _ in 0..5 {
        scripts.before_tick(&mut w, 193, &ModOptions::default());
        hit(&mut w, id, None, -10);
        w.tick += 1;
        scripts.after_tick(&mut w, 193, &ModOptions::default());
        assert_eq!(scripts.faults().next(), None);
    }
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    hit(&mut w, id, None, 2);
    w.tick += 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(
        scripts.faults().next(),
        Some((1, 6, Fault::Vm(VmFault::Runtime(Some(1)))))
    );
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    assert!(w.gameplay_events.is_none());
}

#[test]
fn no_access_and_no_leaks_across_scripts_or_ticks() {
    let mut w = testkit::combat_game(193);
    let mut scripts = Scripts::new(&[
        Program::compile(
            r#"
            if io or os or load or _G or _changes or order or debug or require or math or string
                or game.seed or game.world or leaked then missing() end
            leaked = true
            memory.runs = (memory.runs or 0) + 1
            unit.set_health(game.units[1], 9)
        "#,
            &["start"],
            Some(1),
            true,
        )
        .unwrap(),
        Program::compile(
            r#"
            if memory.runs or leaked then missing() end
            memory.hp = game.units[1].health
            unit.repair(game.units[1], 3)
        "#,
            &["start"],
            Some(1),
            true,
        )
        .unwrap(),
    ])
    .unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    let id = w
        .objects
        .values()
        .find(|o| live_unit(&w, o.id).is_some())
        .unwrap()
        .id;
    assert_eq!(w.obj(id).unwrap().health, 12);
    w.tick += 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.states[0].memory.0["runs"], MemValue::Int(2));
    assert_eq!(scripts.states[1].memory.0["hp"], MemValue::Int(9));
    assert_eq!(w.obj(id).unwrap().health, 12);
}

#[test]
fn rejected_batches_commit_neither_early_commands_notices_nor_memory() {
    for (source, fault) in [
        ("while true do end", Fault::Vm(VmFault::Fuel)),
        (
            "local s = 'x'; while true do s = s .. s end",
            Fault::Vm(VmFault::Memory),
        ),
        ("missing()", Fault::Vm(VmFault::Runtime(Some(2)))),
        ("memory.u = game.units[1]", Fault::Vm(VmFault::State)),
        ("memory = {}", Fault::Vm(VmFault::State)),
        ("memory.k = '\\255'", Fault::Vm(VmFault::State)),
        (
            "for i in range(1,257) do memory['v' .. i] = true end",
            Fault::Vm(VmFault::State),
        ),
        ("unit.set_health({id=game.units[1].id}, 1)", Fault::Target),
        ("unit.repair(nil, 1)", Fault::Target),
        ("unit.set_health(game.units[1], 0)", Fault::Value),
        ("unit.set_health(game.units[1], 2147483648)", Fault::Value),
        (
            "unit.set_health(game.units[1], game.units[1].max_health + 1)",
            Fault::Value,
        ),
        ("unit.set_speed(game.units[1], '150')", Fault::Value),
        ("unit.set_firepower(game.units[1], 301)", Fault::Value),
        ("unit.set_armour(game.units[1], 24)", Fault::Value),
        ("unit.repair(game.units[1], -10)", Fault::Value),
        ("game.notify('twice')", Fault::Message),
        (
            "for i in range(1,128) do unit.repair(game.units[1], 1) end",
            Fault::TooMany,
        ),
    ] {
        let mut w = testkit::combat_game(193);
        let before = glasnost_sim::save::state_hash(&w);
        let mut scripts = Scripts::new(&[
            program(&format!(
                "unit.set_health(game.units[1], 1); memory.x = 2; game.notify('wrong')\n{source}"
            )),
            program("game.notify('ok')"),
        ])
        .unwrap();
        scripts.before_tick(&mut w, 193, &ModOptions::default());
        assert_eq!(
            scripts.faults().collect::<Vec<_>>(),
            [(1, 0, fault)],
            "{source}"
        );
        assert!(scripts.states[0].memory.is_empty());
        assert_eq!(scripts.notices, ["ok"]);
        assert_eq!(glasnost_sim::save::state_hash(&w), before);
    }
}

#[test]
fn notices_are_bounded_and_unsupported_movement_has_no_speed_handle() {
    let mut w = testkit::combat_game(193);
    for text in ["''", "'\\n'", "'é'", "42", &format!("'{}'", "x".repeat(97))] {
        let mut scripts = Scripts::new(&[program(&format!("game.notify({text})"))]).unwrap();
        scripts.before_tick(&mut w, 193, &ModOptions::default());
        assert_eq!(
            scripts.faults().next(),
            Some((1, 0, Fault::Message)),
            "{text}"
        );
        assert!(scripts.notices.is_empty());
    }

    // Model a mobile unit whose locomotor does not consume speed_bonus.
    let id = cart(&w);
    w.obj_mut(id).unwrap().drive = None;
    let mut scripts = Scripts::new(&[program(&format!(
        "for _, u in ipairs(game.units) do
            if u.id == {} then
                if u.speed then missing() end
                unit.set_speed(u, 125)
            end
        end",
        id.0
    ))])
    .unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), Some((1, 0, Fault::Value)));
}

// spec: S-0201 claim 1, S-0414 claim 8. The final tick does not advance
// the world's tick number, but does advance the count of completed ticks.
#[test]
fn the_final_timer_and_fault_are_delivered_once() {
    let mut g = game();
    let scripts = [
        Program::compile(
            "if game.tick ~= 4 then missing() end
             if memory.fired then missing() end
             memory.fired = true
             game.notify('last')",
            &[],
            Some(4),
            false,
        )
        .unwrap(),
        Program::compile("missing()", &[], Some(4), false).unwrap(),
    ];
    g.set_gameplay_scripts(&scripts).unwrap();
    g.world.econ.end.ended = Some(0);
    g.world.econ.end.over = Some(3);
    g.world.econ.end.committed = true;
    for _ in 0..3 {
        g.step();
        assert!(g.gameplay_notices().is_empty());
        assert_eq!(g.gameplay_faults().count(), 0);
    }
    g.step();
    assert!(g.outcome().is_some());
    assert_eq!(g.replay().ticks, 4);
    assert_eq!(g.gameplay_notices(), ["last"]);
    assert_eq!(
        g.gameplay_faults().collect::<Vec<_>>(),
        [(2, 4, Fault::Vm(VmFault::Runtime(Some(1))))]
    );
    let bytes = g.save();
    g.step();
    assert_eq!(g.save(), bytes);
    let mut loaded = load(&bytes, &scripts).unwrap();
    loaded.step();
    assert_eq!(loaded.save(), bytes);
    assert!(loaded.gameplay_notices().is_empty());
}

#[test]
fn bursts_preserve_the_matching_prefix_independent_subscriptions_and_the_timer() {
    let mut w = testkit::combat_game(193);
    let id = cart(&w);
    let mut scripts = Scripts::new(&[
        Program::compile(r#"
            if #game.events ~= 129 or game.dropped ~= 13 or game.events[129].kind ~= "timer"
                or game.events[128].health ~= game.events[1].before - 128 then missing() end
            local u = game.events[1].unit
            if u ~= game.events[128].unit or u.health ~= game.events[1].before - 140 then missing() end
            for i in range(1,128) do unit.repair(u, 1) end
        "#, &["entered", "damaged"], Some(1), false).unwrap(),
        Program::compile(r#"
            if #game.events ~= 1 or game.dropped ~= 0 or game.events[1].kind ~= "entered"
                or game.events[1].attacker_id then missing() end
            game.notify("fresh")
        "#, &["entered"], None, false).unwrap(),
    ]).unwrap();
    let before = w.obj(id).unwrap().health;
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    for _ in 0..140 {
        hit(&mut w, id, None, 1);
    }
    testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, testkit::cell(0, 0), 0);
    w.tick += 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.notices, ["fresh"]);
    assert_eq!(w.obj(id).unwrap().health, before - 12);
}

#[test]
fn the_roster_is_bounded_and_event_subjects_outside_it_still_work() {
    let mut w = testkit::combat_game(193);
    for _ in 0..256 {
        let id = glasnost_sim::objects::create(&mut w, Kind::Vehicle, 0, Some(HouseId(0)));
        w.obj_mut(id).unwrap().on_map = true;
    }
    let mut scripts = Scripts::new(&[Program::compile(
        r#"
        if not game.units_truncated or #game.units ~= 256 then missing() end
        local last = -1
        for _, u in ipairs(game.units) do
            if u.id <= last then missing() end
            last = u.id
        end
        local extra = game.events[1].unit
        if extra.id <= last then missing() end
        unit.set_health(extra, 5)
    "#,
        &["entered"],
        None,
        true,
    )
    .unwrap()])
    .unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    let extra = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, testkit::cell(0, 0), 0);
    w.tick += 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(w.obj(extra).unwrap().health, 5);
}

// spec: S-0301, S-0302. The fullest observation has a complete roster
// plus a distinct subject and attacker outside it for each delivered hit.
#[test]
fn combat_snapshots_fit_the_vm_budget_at_both_observation_limits() {
    let mut w = testkit::combat_game(193);
    let ids: Vec<_> = (0..512)
        .map(|_| {
            let id = glasnost_sim::objects::create(&mut w, Kind::Vehicle, 0, Some(HouseId(0)));
            let o = w.obj_mut(id).unwrap();
            o.on_map = true;
            o.combat.ammo = 9;
            o.combat.reload_left = Some(7);
            o.combat.rearm_until = 5;
            id
        })
        .collect();
    let mut scripts = Scripts::new(&[Program::compile(
        r#"
        if #game.units ~= 256 or #game.events ~= 128 then missing() end
        local last = game.units[256].id
        for _, e in ipairs(game.events) do
            if e.unit.id <= last or e.attacker.id <= last or not e.unit.rank
                or e.attacker.ammo ~= 9 or e.unit.reload_left ~= 7
                or e.attacker.rearm_until ~= 5 then missing() end
            unit.repair(e.unit, 1)
        end
        "#,
        &["damaged"],
        None,
        true,
    )
    .unwrap()])
    .unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    for &[subject, attacker] in ids[256..].as_chunks::<2>().0 {
        hit(&mut w, subject, Some(attacker), 1);
    }
    w.tick += 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(scripts.activations(), [1]);
}

fn load(bytes: &[u8], scripts: &[Program]) -> Result<Game, SaveError> {
    Game::load_with_scripts(bytes, fixture::rules(), fixture::catalogue(), None, scripts)
}

#[test]
fn a_sparse_map_caps_the_scan_even_when_the_roster_is_not_full() {
    let mut w = testkit::combat_game(193);
    for _ in w.objects.len()..8192 {
        glasnost_sim::objects::create(&mut w, Kind::Vehicle, 0, Some(HouseId(0)));
    }
    let mut scripts = Scripts::new(&[Program::compile(
        r#"
        local e = game.events[1]
        if not game.units_truncated or #game.units >= 256 then missing() end
        for _, u in ipairs(game.units) do
            if u.id == e.id then missing() end
        end
        unit.set_health(e.unit, 8)
        "#,
        &["entered"],
        None,
        true,
    )
    .unwrap()])
    .unwrap();
    scripts.before_tick(&mut w, 193, &ModOptions::default());
    let id = testkit::spawn(&mut w, Kind::Vehicle, "BUGGY", 0, testkit::cell(0, 0), 0);
    w.tick += 1;
    scripts.after_tick(&mut w, 193, &ModOptions::default());
    assert_eq!(scripts.faults().next(), None);
    assert_eq!(w.obj(id).unwrap().health, 8);
}

#[test]
fn full_memory_for_every_script_round_trips_in_both_save_paths() {
    let p = program(&format!(
        "for i in range(0, 63) do memory['{}' .. (100 + i)] = '{}' end",
        "k".repeat(125),
        "x".repeat(128)
    ));
    let programs = vec![p; MAX_SCRIPTS];
    let mut g = game();
    g.set_gameplay_scripts(&programs).unwrap();
    g.step();
    assert_eq!(g.gameplay_faults().next(), None);
    let (bytes, hash) = g.save_and_state_hash();
    assert_eq!(g.save(), bytes);
    let loaded = load(&bytes, &programs).unwrap();
    assert_eq!(loaded.save_and_state_hash(), (bytes, hash));
}

#[test]
fn runs_observation_saves_and_replay_agree_even_with_a_faulted_sibling() {
    let programs = [
        Program::compile(
            r#"
            if game.tick == 0 then
                if memory.started then missing() end
                memory.started = true
                game.notify("start")
            else
                if not memory.started then missing() end
                memory.n = (memory.n or 0) + 1
                if memory.n * 3 ~= game.tick then missing() end
                game.notify("pulse")
            end
        "#,
            &["start"],
            Some(3),
            false,
        )
        .unwrap(),
        Program::compile("missing()", &[], Some(5), true).unwrap(),
    ];
    let mut a = game();
    let mut b = game();
    assert!(a.gameplay_activations().is_empty());
    let plain = a.state_hash();
    a.set_gameplay_scripts(&programs).unwrap();
    b.set_gameplay_scripts(&programs).unwrap();
    assert_eq!(a.gameplay_activations(), [0, 0]);
    assert_ne!(a.state_hash(), plain);
    let mut c = load(&a.save(), &programs).unwrap();
    for tick in 1..=15 {
        a.step();
        b.step_observing(|_| {});
        c.step();
        let (save, hash) = a.save_and_state_hash();
        assert_eq!(a.save(), save);
        assert_eq!(a.state_hash(), hash);
        assert_eq!(b.state_hash(), hash);
        assert_eq!(c.state_hash(), hash);
        // The start and successful timers count. A faulted batch never does.
        assert_eq!(a.gameplay_activations(), [1 + tick / 3, 0]);
        assert_eq!(b.gameplay_activations(), a.gameplay_activations());
        let expected: &[&str] = if tick == 1 {
            &["start"]
        } else if tick % 3 == 0 {
            &["pulse"]
        } else {
            &[]
        };
        for g in [&a, &b, &c] {
            assert_eq!(g.gameplay_notices(), expected);
            assert_eq!(g.gameplay_faults().count(), usize::from(tick >= 5));
        }
        if tick == 7 {
            c = load(&save, &programs).unwrap();
            // Observation counters reset on load without affecting saves or hashes.
            assert_eq!(c.gameplay_activations(), [0, 0]);
            assert_eq!(c.state_hash(), hash);
            assert_eq!(c.save(), save);
            assert_eq!(
                c.gameplay_faults().next(),
                Some((2, 5, Fault::Vm(VmFault::Runtime(Some(1)))))
            );
        }
    }
    assert_eq!(c.gameplay_activations(), [3, 0]); // Timers at 9, 12 and 15.
    assert!(a.set_gameplay_scripts(&programs).is_err());
    let rerun = Game::run_replay_with_scripts(
        a.replay(),
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        None,
        &programs,
        |_| {},
    )
    .unwrap();
    assert_eq!(a.state_hash(), rerun.state_hash());
    assert_eq!(rerun.gameplay_activations(), a.gameplay_activations());
}

#[test]
fn program_inputs_and_saved_memory_are_checked_before_execution() {
    let p =
        |source, every, units| Program::compile(source, &["entered"], Some(every), units).unwrap();
    let one = p("memory.counter = 1", 10, true);
    let two = program("game.notify('ok')");
    let scripts = [one.clone(), two.clone()];
    let mut g = game();
    assert!(load(&g.save(), &scripts).is_err());
    g.set_gameplay_scripts(&scripts).unwrap();
    let bytes = g.save();
    assert!(!bytes.windows(14).any(|s| s == b"memory.counter"));
    assert!(Game::load(&bytes, fixture::rules(), fixture::catalogue()).is_err());
    for wrong in [
        vec![],
        vec![one.clone()],
        vec![two.clone(), one],
        vec![p("memory.counter = 2", 10, true), two.clone()],
        vec![p("memory.counter = 1", 11, true), two.clone()],
        vec![p("memory.counter = 1", 10, false), two.clone()],
        vec![
            Program::compile("memory.counter = 1", &["captured"], Some(10), true).unwrap(),
            two,
        ],
    ] {
        assert!(load(&bytes, &wrong).is_err());
        assert!(
            Game::run_replay_with_scripts(
                g.replay(),
                fixture::rules(),
                &fixture::map(),
                fixture::catalogue(),
                None,
                &wrong,
                |_| panic!()
            )
            .is_err()
        );
    }
    assert!(load(&bytes[..bytes.len() - 1], &scripts).is_err());
    let mut extra = bytes;
    extra.push(0);
    assert!(load(&extra, &scripts).is_err());
    let mut bad = Scripts::new(&scripts).unwrap();
    bad.states[0]
        .memory
        .0
        .insert("a".repeat(129), MemValue::Int(1));
    assert!(Scripts::restore(&scripts, &bad.encode(Vec::new()), 1, false).is_err());
    bad.states[0].memory.0.clear();
    bad.states[0].fault = Some((2, Fault::TooMany));
    assert!(Scripts::restore(&scripts, &bad.encode(Vec::new()), 1, false).is_err());
    assert!(Scripts::restore(&scripts, &[0; 60000], 1, false).is_err());
}

#[test]
fn restored_batches_must_be_possible_at_the_saved_tick() {
    let start = [program("memory.started = true")];
    let mut g = game();
    g.set_gameplay_scripts(&start).unwrap();
    g.world.tick = 1; // The replay still records zero completed ticks.
    assert!(load(&g.save(), &start).is_err());
    g.world.tick = 0;
    g.step();
    g.world.tick = 0; // A restored game must not repeat its start batch.
    assert!(load(&g.save_and_state_hash().0, &start).is_err());

    let valid = |scripts: &Scripts, ticks| {
        Scripts::restore(
            &scripts.programs,
            &scripts.encode(Vec::new()),
            ticks,
            scripts.has_ext_state(),
        )
        .is_ok()
    };
    let mut scripts = Scripts::new(&start).unwrap();
    assert!(valid(&scripts, 0));
    scripts.states[0]
        .memory
        .0
        .insert("started".into(), MemValue::Int(1));
    assert!(!valid(&scripts, 0));
    assert!(valid(&scripts, 1));
    scripts.states[0].fault = Some((0, Fault::Value));
    assert!(!valid(&scripts, 1)); // A failed start cannot commit memory.
    scripts.states[0].memory.0.clear();
    assert!(!valid(&scripts, 0));
    assert!(valid(&scripts, 1));
    scripts.states[0].fault = Some((1, Fault::Value));
    assert!(!valid(&scripts, 1)); // There is no post-tick subscription.

    let timer = Program::compile("memory.n = game.tick", &[], Some(5), false).unwrap();
    let mut scripts = Scripts::new(&[timer]).unwrap();
    scripts.states[0]
        .memory
        .0
        .insert("n".into(), MemValue::Int(5));
    assert!(!valid(&scripts, 4));
    assert!(valid(&scripts, 5));
    scripts.states[0].fault = Some((5, Fault::TooMany));
    assert!(!valid(&scripts, 10)); // No successful timer before the fault.
    scripts.states[0].fault = Some((9, Fault::TooMany));
    assert!(!valid(&scripts, 10));
    scripts.states[0].fault = Some((10, Fault::TooMany));
    assert!(valid(&scripts, 10));
}

#[test]
fn gameplay_and_ai_inputs_are_bound_together_in_either_install_order() {
    use crate::lua;
    use glasnost_sim::world::AiSeat;
    let new = || {
        let mut setup = fixture::setup(193);
        setup.ai = vec![AiSeat {
            script: lua::ID,
            ..AiSeat::DEFAULT
        }];
        Game::new(
            fixture::rules(),
            &fixture::map(),
            "duel",
            fixture::catalogue(),
            setup,
        )
        .unwrap()
    };
    let mut a = new();
    let mut b = new();
    let ai = lua::Program::compile("memory.a = true").unwrap();
    let scripts = [program("memory.n = 1")];
    a.set_lua_program(&ai).unwrap();
    a.set_gameplay_scripts(&scripts).unwrap();
    b.set_gameplay_scripts(&scripts).unwrap();
    b.set_lua_program(&ai).unwrap();
    a.step();
    b.step();
    assert_eq!(a.save(), b.save());
    let bytes = a.save();
    assert!(load(&bytes, &scripts).is_err());
    assert!(
        Game::load_with_lua(&bytes, fixture::rules(), fixture::catalogue(), Some(&ai)).is_err()
    );
    let g = Game::load_with_scripts(
        &bytes,
        fixture::rules(),
        fixture::catalogue(),
        Some(&ai),
        &scripts,
    )
    .unwrap();
    assert_eq!(g.save(), bytes);
    let rerun = Game::run_replay_with_scripts(
        a.replay(),
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        Some(&ai),
        &scripts,
        |_| {},
    )
    .unwrap();
    assert_eq!(a.state_hash(), rerun.state_hash());
}

#[test]
fn only_local_regular_matches_can_install_and_restore_gameplay_scripts() {
    use glasnost_sim::deathmatch::Mode;

    let p = program("");
    let scripts = std::slice::from_ref(&p);
    let mut normal = game();
    assert!(normal.set_gameplay_scripts(&[]).is_err());
    assert!(
        normal
            .set_gameplay_scripts(&vec![p.clone(); MAX_SCRIPTS + 1])
            .is_err()
    );
    normal.set_gameplay_scripts(scripts).unwrap();
    // Both sides of a save must describe a regular, local skirmish.
    for (sandbox, network, mode) in [
        (true, false, Mode::Standard),
        (false, true, Mode::Standard),
        (false, false, Mode::AllBaseUnits),
        (false, false, Mode::Deathmatch(vec![])),
    ] {
        let mut mismatched = load(&normal.save(), scripts).unwrap();
        let world = &mut mismatched.world.econ;
        world.end.active = !sandbox;
        world.settings.network = network;
        world.settings.mode = mode.clone();
        assert!(load(&mismatched.save(), scripts).is_err());
        assert!(mismatched.set_gameplay_scripts(scripts).is_err());

        let mut setup = fixture::setup(193);
        setup.sandbox = sandbox;
        setup.skirmish.network = network;
        setup.skirmish.mode = mode;
        let mut g = Game::from_start(game().world, &fixture::map(), "duel", setup);
        assert!(g.set_gameplay_scripts(scripts).is_err());
        assert_eq!(g.gameplay_script_count(), 0);
    }
}

#[test]
fn gameplay_log_is_bounded_sanitized_non_hashed_and_preserves_command_budget() {
    // 1. Logging 40 entries + 128 gameplay commands does not trip Fault::TooMany.
    let loud = Program::compile(
        r#"
        game.log("gp\r\n\x07ok")
        game.log(99)
        game.log(true)
        game.log(false)
        game.log(nil)
        local long = "0123456789"
        for i in range(1, 5) do long = long .. long end
        game.log(long)
        for i in range(1, 40) do
            game.log("extra-" .. i)
        end
        for i in range(1, 128) do
            unit.set_health(game.units[1], 10)
        end
        "#,
        &["start"],
        None,
        true,
    )
    .unwrap();
    let silent = Program::compile(
        r#"
        for i in range(1, 128) do
            unit.set_health(game.units[1], 10)
        end
        "#,
        &["start"],
        None,
        true,
    )
    .unwrap();

    let mut a = game();
    a.set_gameplay_scripts(std::slice::from_ref(&loud)).unwrap();
    let mut b = game();
    b.set_gameplay_scripts(std::slice::from_ref(&silent))
        .unwrap();
    let mut c = game();
    c.set_gameplay_scripts(std::slice::from_ref(&loud)).unwrap();

    for _ in 0..5 {
        a.step();
        b.step();
        c.step();
    }
    assert_eq!(a.gameplay_faults().next(), None);
    let logs = a.take_gameplay_logs();
    assert_eq!(logs.len(), crate::lua_host::MAX_LOGS);
    assert_eq!(logs[0], (1, "gpok".into()));
    assert_eq!(logs[1], (1, "99".into()));
    assert_eq!(logs[2], (1, "true".into()));
    assert_eq!(logs[3], (1, "false".into()));
    assert_eq!(logs[4], (1, "nil".into()));
    assert_eq!(logs[5].1.len(), crate::lua_host::MAX_LOG_BYTES);
    assert!(
        logs.iter()
            .all(|(idx, s)| *idx == 1 && s.bytes().all(|b| (0x20..=0x7E).contains(&b)))
    );
    assert!(a.take_gameplay_logs().is_empty());

    // World state hash matches silent script bit-for-bit.
    assert_eq!(
        glasnost_sim::save::state_hash(&a.world),
        glasnost_sim::save::state_hash(&b.world)
    );
    // Drained vs undrained Game::state_hash and save bytes are bit-identical.
    assert_eq!(a.state_hash(), c.state_hash());
    assert_eq!(a.save(), c.save());

    // Replay with the loud script produces the exact same Game::state_hash.
    let rerun = Game::run_replay_with_scripts(
        a.replay(),
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        None,
        std::slice::from_ref(&loud),
        |_| {},
    )
    .unwrap();
    assert_eq!(a.state_hash(), rerun.state_hash());
}

#[test]
fn linked_gameplay_binds_options_subscriptions_and_modules_through_save_and_replay() {
    let entry = "local t = require('lib')
        if t ~= require('lib') or t.tick ~= game.tick then missing() end
        memory.last = t";
    let module = "game.order_group({}, 'stop')
        for i in range(1, 32) do game.house(0) end
        game.log(game.tick)
        return {tick = game.tick, roll = game.rand()}";
    let plan = crate::lua_host::test_plan(entry, module);
    let v2 = ProgramOptions::v2();
    let compile = |plan, events: &[&str], every, units, options| {
        Program::compile_linked(plan, events, every, units, options).unwrap()
    };
    let p = compile(&plan, &["start"], Some(1), true, v2);
    let changed = crate::lua_host::test_plan(entry, &format!("{module}\n-- revision"));
    let other = compile(&changed, &["start"], Some(1), true, v2);
    for different in [
        other.clone(),
        compile(&plan, &[], Some(1), true, v2),
        compile(&plan, &["start"], Some(2), true, v2),
        compile(&plan, &["start"], Some(1), false, v2),
        compile(&plan, &["start"], Some(1), true, ProgramOptions::default()),
        compile(
            &plan,
            &["start"],
            Some(1),
            true,
            ProgramOptions { houses: true, ..v2 },
        ),
        Program::compile_with(entry, &["start"], Some(1), true, v2).unwrap(),
    ] {
        assert_ne!(p.digest(), different.digest());
        assert_ne!(
            derive_prng_seed(193, 0, p.digest()),
            derive_prng_seed(193, 0, different.digest())
        );
    }
    assert!(Program::compile_linked(&plan, &[], None, false, v2).is_err());
    assert!(
        Program::compile_linked(
            &plan,
            &["victory"],
            None,
            false,
            ProgramOptions {
                api_version: Some(VERSION),
                ..Default::default()
            }
        )
        .is_err()
    );

    let failure = crate::lua_host::test_plan("require('lib')", "game.log('discard')\r\nmissing()");
    let sibling = compile(&failure, &["start"], None, false, ProgramOptions::default());
    let programs = [p, sibling.clone()];
    let mut g = game();
    g.set_gameplay_scripts(&programs).unwrap();
    g.step();
    assert_eq!(g.gameplay_activations(), [2, 0]);
    assert_eq!(g.take_gameplay_logs(), [(1, "0".into()), (1, "1".into())]);
    assert_eq!(g.gameplay_fault_location(1), None);
    assert_eq!(
        g.gameplay_fault_location(2).as_deref(),
        Some("base:helper line 2")
    );
    let bytes = g.save();
    assert!(load(&bytes, &[other, sibling]).is_err());
    let mut restored = load(&bytes, &programs).unwrap();
    assert_eq!(
        restored.gameplay_fault_location(2),
        g.gameplay_fault_location(2)
    );
    assert_eq!(restored.save(), bytes);
    g.step();
    restored.step();
    assert_eq!(g.gameplay_activations(), [3, 0]);
    assert_eq!(restored.state_hash(), g.state_hash());
    let replayed = Game::run_replay_with_scripts(
        g.replay(),
        fixture::rules(),
        &fixture::map(),
        fixture::catalogue(),
        None,
        &programs,
        |_| {},
    )
    .unwrap();
    assert_eq!(replayed.state_hash(), g.state_hash());
}

#[test]
fn linked_gameplay_shares_batch_limits_and_discards_failed_work() {
    let v1 = ProgramOptions::default();
    let v2 = ProgramOptions::v2();
    let point = fixture::at(0, 0);
    let spawn = format!("game.spawn_unit('CART', 0, {}, {})", point.x, point.y);
    let spawns = format!("for i in range(1, 16) do {spawn} end");
    let text = "x".repeat(128);
    let weighted = format!("for i in range(1, 60) do memory['v' .. i] = '{text}' end");
    let weighted_more = format!("for i in range(1, 60) do memory['w' .. i] = '{text}' end");
    let commands = "for i in range(1, 65) do unit.set_health(game.units[1], 1) end";
    let invalid_state = Fault::Vm(VmFault::State);
    for (options, module, after, expected, category) in [
        (v1, "memory.t = {}", "", invalid_state, None),
        (
            v1,
            "for i in range(1, 64) do memory['k' .. i] = i end",
            "memory.extra = 1",
            invalid_state,
            None,
        ),
        (v1, commands, commands, Fault::TooMany, None),
        (
            v2,
            weighted.as_str(),
            weighted_more.as_str(),
            invalid_state,
            None,
        ),
        (
            v2,
            "for i in range(1, 32) do game.house(0) end",
            "game.house(0)",
            Fault::Budget,
            Some("queries"),
        ),
        (
            v2,
            spawns.as_str(),
            spawn.as_str(),
            Fault::Budget,
            Some("spawn"),
        ),
        // Each group validation wait pays the query fuel surcharge even for
        // empty groups. The loop alone takes about 196,000 instructions.
        (
            v2,
            "local i = 0 while i < 49000 do i = i + 1 end",
            "for i in range(1, 10) do game.order_group({}, 'stop') end",
            Fault::Vm(VmFault::Fuel),
            None,
        ),
    ] {
        let init = if options == v2 { "game.rand()" } else { "" };
        let entry = format!("game.log('discard') {init} require('lib')\n{after}");
        let plan = crate::lua_host::test_plan(&entry, module);
        let p = Program::compile_linked(&plan, &["start"], None, true, options).unwrap();
        let mut scripts = Scripts::new(&[p]).unwrap();
        let mut w = game().world;
        let before = glasnost_sim::save::state_hash(&w);
        scripts.before_tick(&mut w, 193, &ModOptions::default());
        assert_eq!(scripts.faults().next(), Some((1, 0, expected)), "{module}");
        if let Some(category) = category {
            assert!(scripts.fault_detail(1).unwrap().contains(category));
        }
        assert_eq!(glasnost_sim::save::state_hash(&w), before);
        assert!(scripts.states[0].memory.is_empty());
        assert_eq!(scripts.prng, [None]);
        assert!(scripts.logs.is_empty());
        assert_eq!(scripts.activations(), [0]);
    }
}
