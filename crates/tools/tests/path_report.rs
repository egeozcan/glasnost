//! Pathing reports end to end on the synthetic skirmish (M8 A4): the
//! client model keeps its ring while the person plays, saves a report on
//! the key's call, and the tool replays it, reproduces the capture's hash
//! and names a unit that was refused a step and what refused it; a damaged
//! or mismatched report is refused with a clear reason. Invented data, no
//! game files. Our own diagnostics; no spec applies.

use std::sync::Mutex;

use glasnost_ai::fixture;
use glasnost_ai::game::Game;
use glasnost_app::game::capture::{self, Bundle, Look};
use glasnost_app::game::play::{Play, local_house};
use glasnost_sim::econ::setup::{self, Player, Settings};
use glasnost_sim::orders::Order;
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::testkit;
use glasnost_sim::world::{ObjectId, Target};
use glasnost_tools::desync::Inputs;
use glasnost_tools::path_report::{self, Options};

mod linked_mods;

/// The reports the test store keeps.
static SAVED: Mutex<Vec<(String, Vec<u8>)>> = Mutex::new(Vec::new());

fn save_test(name: &str, bytes: &[u8]) -> Result<String, String> {
    SAVED
        .lock()
        .expect("the store")
        .push((name.into(), bytes.to_vec()));
    Ok(format!("the test store as {name}"))
}

fn refuse(_: &str, _: &[u8]) -> Result<String, String> {
    Err("the disk is full".into())
}

/// The person's game on the cramped map: a clearing whose only way out is
/// a land bridge three cells wide, with eight of the person's vehicles in
/// it.
fn start() -> Play {
    start_with(true)
}

/// [`start`], with the person's eight vehicles only when `units`.
fn start_with(units: bool) -> Play {
    let rules = fixture::rules();
    let players = [
        Player {
            name: "Person".into(),
            country: "Alphaland".into(),
            ..Default::default()
        },
        Player {
            name: "Machine".into(),
            country: "Betaland".into(),
            ai: true,
            ..Default::default()
        },
    ];
    let s = setup::skirmish(&rules, &players, Settings::default(), 0, 7);
    let local = local_house(&s).expect("one person's house");
    let mut game = Game::new(
        rules,
        &fixture::map_cramped(4),
        "synthetic-cramped",
        fixture::catalogue(),
        s,
    )
    .expect("the synthetic skirmish loads");
    let pocket = fixture::at(-fixture::START_DX, 0);
    for dx in -2..=2 {
        for dy in [-2, 2] {
            if units && (dx % 2 == 0 || dy < 0) {
                let cell = glasnost_map::CellXY::new(pocket.x + dx, pocket.y + dy);
                testkit::spawn(&mut game.world, Kind::Vehicle, "GUNNER", local.0, cell, 0);
            }
        }
    }
    Play::new(game, Some(local))
}

fn step(p: &mut Play, n: i32) {
    for _ in 0..n {
        assert!(p.step_by(|g| {
            g.step();
            true
        }));
    }
}

fn mobile(p: &Play) -> Vec<ObjectId> {
    p.game
        .world
        .objects
        .values()
        .filter(|o| {
            o.owner == p.local && o.on_map && matches!(o.kind, Kind::Vehicle | Kind::Infantry)
        })
        .map(|o| o.id)
        .collect()
}

/// Plays a while, sends every unit of the person's through the bridge at
/// once, marks, plays on and saves a report.
fn played() -> (Play, Bundle) {
    let mut p = start();
    step(&mut p, 30);
    let units = mobile(&p);
    assert!(units.len() >= 2, "the person has units");
    let pocket = fixture::at(-fixture::START_DX, 0);
    let goal = glasnost_map::CellXY::new(pocket.x + 14, pocket.y);
    p.selection = units.clone();
    let orders: Vec<Order> = units
        .iter()
        .map(|&actor| Order::Behaviour {
            actor,
            behaviour: Behaviour::Move,
            attack_move: false,
            target: None,
            dest: Some(Target::Cell(goal)),
        })
        .collect();
    assert!(p.issue(orders) > 0, "the moves are taken");
    step(&mut p, 40);
    let mark = p.game.world.tick;
    p.capture.mark(mark);
    step(&mut p, 120);
    let look = Look {
        local: p.local.map(|h| h.0),
        selection: p.selection.iter().map(|o| o.0).collect(),
        speed: p.capture.speed,
        ..Default::default()
    };
    let (text, b) = capture::save_report(&mut p, false, look, Some(save_test));
    let b = b.unwrap_or_else(|| panic!("no report: {text}"));
    assert!(text.contains("saved to the test store"), "{text}");
    assert_eq!(b.marks, vec![mark]);
    (p, b)
}

#[test]
fn a_gameplay_report_explains_the_missing_programs_before_map_lookup() {
    let mut game = start().game.into_inner();
    let program =
        glasnost_ai::gameplay::Program::compile("memory.n = 1", &["start"], None, false).unwrap();
    game.set_gameplay_scripts(&[program]).unwrap();
    let mut p = Play::new(game, None);
    step(&mut p, 60);
    let mut b = p.capture.bundle(&p.game, false, Look::default()).unwrap();
    // Neither the packaged map nor the patched rules are in an installation.
    b.rules_hash = "from-a-mod".into();
    b.map_hash = "packaged-map".into();
    let error = path_report::inputs_for(&b, None).err().unwrap();
    assert!(error.0.contains("gameplay scripts"), "{error}");
}

#[test]
fn path_report_mod_and_mod_dir_replay_gameplay_and_named_ai_snapshots() {
    use glasnost_ai::scripts::MOD_ID_BASE;
    use glasnost_sim::world::AiSeat;

    let dir = std::env::temp_dir().join(format!("glasnost-path-mod-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mod_dir = dir.join("unpacked");
    std::fs::create_dir_all(&mod_dir).unwrap();
    std::fs::write(
        mod_dir.join("mod.json"),
        r#"{
            "schema": 1,
            "name": "PathMod",
            "ais": [{"name": "Scout", "file": "scout.lua"}],
            "scripts": [{"file": "gp.lua", "events": ["start"]}]
        }"#,
    )
    .unwrap();
    std::fs::write(
        mod_dir.join("scout.lua"),
        "memory.step = (memory.step or 0) + 1",
    )
    .unwrap();
    std::fs::write(mod_dir.join("gp.lua"), "memory.ok = true").unwrap();

    let mod_zip = dir.join("pathmod.zip");
    glasnost_app::game::mod_package::pack::pack(&mod_dir, &mod_zip).unwrap();
    let mod_set = glasnost_app::game::mod_package::load_mod_set(&[
        glasnost_app::game::mod_package::ModInput::Dir(mod_dir.clone()),
    ])
    .unwrap();

    let mut setup = fixture::setup(7);
    setup.ai = vec![
        AiSeat {
            script: MOD_ID_BASE,
            ..AiSeat::DEFAULT
        },
        AiSeat::DEFAULT,
    ];
    let mut game = Game::new(
        fixture::rules(),
        &fixture::map(),
        "synthetic",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    game.set_lua_programs(None, &mod_set.ai_programs()).unwrap();
    game.set_gameplay_scripts(mod_set.scripts()).unwrap();
    let mut p = Play::new(game, None);
    step(&mut p, 60);
    let b = p.capture.bundle(&p.game, false, Look::default()).unwrap();
    let bundle_path = dir.join("modded.gpath");
    std::fs::write(&bundle_path, b.to_bytes()).unwrap();

    // Without `--mod` / `--mod-dir`, `inputs_for` refuses because gameplay scripts are required.
    assert!(path_report::inputs_for(&b, None).is_err());

    // With `--mod ZIP` and `--mod-dir DIR`, `path_report::parse` and `run` reproduce the hash.
    for (flag, target, out_name) in [
        ("--mod", mod_zip.to_string_lossy().into_owned(), "out-zip"),
        (
            "--mod-dir",
            mod_dir.to_string_lossy().into_owned(),
            "out-dir",
        ),
    ] {
        let out_dir = dir.join(out_name);
        let opts = path_report::parse(&[
            bundle_path.to_string_lossy().into_owned(),
            "--out".into(),
            out_dir.to_string_lossy().into_owned(),
            flag.into(),
            target,
        ])
        .unwrap();
        assert_eq!(opts.mods.len(), 1);
        let (analysis, _) = path_report::run(&opts, None).unwrap();
        assert!(analysis.reproduced, "{flag}: {}", analysis.text);
    }

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn path_report_restores_linked_scripts_and_refuses_changed_providers() {
    use glasnost_app::game::mod_package::load_mod_set;
    use glasnost_sim::world::AiSeat;

    let mods = linked_mods::Mods::new("paths");
    let file = mods.root.join("linked.gpath");
    let parse = |inputs: &[String]| {
        let mut args = vec![file.display().to_string()];
        args.extend_from_slice(inputs);
        path_report::parse(&args).unwrap()
    };
    let set = load_mod_set(&parse(&mods.record()).mods).unwrap();
    let mut setup = fixture::setup(7);
    setup.ai = [glasnost_ai::lua::ID, glasnost_ai::scripts::MOD_ID_BASE]
        .map(|script| AiSeat {
            script,
            ..AiSeat::DEFAULT
        })
        .to_vec();
    let mut game = Game::new(
        fixture::rules(),
        &fixture::map(),
        "synthetic",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    game.set_lua_programs(set.ai(), &set.ai_programs()).unwrap();
    game.set_gameplay_scripts(set.scripts()).unwrap();
    let mut play = Play::new(game, None);
    step(&mut play, 60);
    assert_eq!(play.game.gameplay_activations(), &[1]);
    assert!(play.game.lua_faults().next().is_none());
    let bundle = play
        .capture
        .bundle(&play.game, false, Look::default())
        .unwrap();
    std::fs::write(&file, bundle.to_bytes()).unwrap();

    let restore = mods.restore();
    let pinned = mods.pinned();
    for inputs in [&restore, &pinned] {
        let (analysis, _) = path_report::run(&parse(inputs), None).unwrap();
        assert!(analysis.reproduced, "{}", analysis.text);
    }
    let refused = |inputs: &[String]| path_report::run(&parse(inputs), None).err().unwrap().0;
    let missing = refused(&restore[2..]);
    assert!(missing.contains("requires library 'helpers'"), "{missing}");
    for (name, reason) in [
        ("legacy.lua", "Lua strategy mismatch"),
        ("scout.lua", "Lua strategy mismatch"),
        ("opening.lua", "changed or invalid gameplay scripts"),
    ] {
        let leaf = mods.library.join(name);
        std::fs::write(&leaf, "return 1 -- edited").unwrap();
        let error = refused(&restore);
        assert!(error.contains(reason), "{name}: {error}");
        std::fs::write(leaf, "return 1").unwrap();
    }
    std::fs::write(mods.library.join("unused.lua"), "return 2").unwrap();
    let (analysis, _) = path_report::run(&parse(&restore), None).unwrap();
    assert!(analysis.reproduced, "{}", analysis.text);
    let error = refused(&pinned);
    assert!(
        error.contains("SHA-256") && error.contains("helpers"),
        "{error}"
    );
}

#[test]
fn local_lua_path_report_requires_the_explicit_matching_file() {
    use glasnost_ai::lua::{self, Program};
    use glasnost_sim::world::AiSeat;
    use sha2::{Digest, Sha256};
    let mut setup = fixture::setup(7);
    setup.ai = vec![
        AiSeat {
            script: lua::ID,
            ..AiSeat::DEFAULT
        },
        AiSeat::DEFAULT,
    ];
    let mut game = Game::new(
        fixture::rules(),
        &fixture::map(),
        "synthetic",
        fixture::catalogue(),
        setup,
    )
    .unwrap();
    let text = "memory.turn = (memory.turn or 0) + 1";
    game.set_lua_program(&Program::compile(text).unwrap())
        .unwrap();
    let mut p = Play::new(game, None);
    step(&mut p, 60);
    let mut b = p.capture.bundle(&p.game, false, Look::default()).unwrap();
    // The snapshot binds the actual program. The report's setup must
    // stay independent of the bundled opponent in either build.
    let setup = postcard::to_allocvec(&p.game.replay().setup).unwrap();
    assert_eq!(
        b.setup_hash,
        glasnost_net::sim::hex(&Sha256::digest(setup).into())
    );
    let inputs = Inputs::synthetic(&b.rules_hash).unwrap();
    assert!(path_report::analyse(&b, &inputs, &Options::default()).is_err());
    let path = std::env::temp_dir().join(format!("glasnost-path-ai-{}.lua", std::process::id()));
    let mut opts = path_report::parse(&[
        "game.gpath".into(),
        "--lua-ai".into(),
        path.to_str().unwrap().into(),
    ])
    .unwrap();
    std::fs::write(&path, "memory.turn = 0").unwrap();
    assert!(path_report::analyse(&b, &inputs, &opts).is_err());
    std::fs::write(&path, text).unwrap();
    assert!(path_report::analyse(&b, &inputs, &opts).unwrap().reproduced);
    b.build.push_str("-other");
    assert!(path_report::analyse(&b, &inputs, &opts).is_err());
    opts.any_build = true;
    assert!(path_report::analyse(&b, &inputs, &opts).unwrap().reproduced);
    std::fs::write(&path, "memory.turn = 0").unwrap();
    assert!(path_report::analyse(&b, &inputs, &opts).is_err());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_saved_report_replays_to_its_capture_and_names_the_blocked() {
    let (p, b) = played();
    let saved = SAVED.lock().unwrap().clone();
    let (name, bytes) = saved
        .iter()
        .find(|(_, bytes)| Bundle::from_bytes(bytes).is_ok_and(|x| x == b))
        .expect("the store has the report");
    assert!(
        name.starts_with("path-") && name.ends_with(".gpath"),
        "{name}"
    );
    assert_eq!(&Bundle::from_bytes(bytes).unwrap(), &b);
    assert_eq!(b.capture_hash, p.game.state_hash());
    assert!(b.snapshot_ticks_run < b.capture_ticks_run);
    let inputs = Inputs::synthetic(&b.rules_hash).expect("the synthetic rules");
    let a = path_report::analyse(&b, &inputs, &Options::default()).expect("the report replays");
    assert!(a.reproduced, "{}", a.text);
    assert!(a.events > 0, "the trace recorded events");
    assert!(a.text.contains("Replay: reproduced"), "{}", a.text);
    assert!(a.png.starts_with(b"\x89PNG"));
    // A unit refused a step by another unit, named with its blocker.
    let line = a
        .text
        .lines()
        .find(|l| l.contains("was refused a step") && l.contains(": #"))
        .unwrap_or_else(|| panic!("no unit was refused a step by another:\n{}", a.text));
    let blocked: u32 = line
        .trim_start()
        .trim_start_matches('#')
        .split(' ')
        .next()
        .and_then(|s| s.parse().ok())
        .expect("the blocked unit's id");
    assert!(a.units.contains(&blocked));
    assert!(a.text.contains(&format!("== #{blocked} (")), "{}", a.text);
    assert!(a.text.contains("path computation"), "{}", a.text);
}

#[test]
fn the_tool_writes_its_outputs_and_dumps_a_tick() {
    let (_, b) = played();
    let dir = std::env::temp_dir().join(format!("glasnost-path-report-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join(b.file_name(1));
    std::fs::write(&file, b.to_bytes()).unwrap();
    let tick = b.snapshot_tick + 5;
    let o = path_report::parse(&[
        file.display().to_string(),
        "--tick".into(),
        tick.to_string(),
    ])
    .unwrap();
    let (a, out) = path_report::run(&o, None).expect("the tool runs");
    assert!(a.reproduced);
    assert_eq!(out, dir.join(file.file_stem().unwrap()));
    assert!(out.join("report.txt").exists());
    assert!(
        std::fs::read(out.join("paths.png"))
            .unwrap()
            .starts_with(b"\x89PNG")
    );
    let dump = std::fs::read_to_string(out.join(format!("state-{tick}.txt"))).unwrap();
    assert!(dump.contains("pos.x = "), "{dump}");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn damaged_and_mismatched_reports_are_refused() {
    let (_, b) = played();
    let bytes = b.to_bytes();
    let mut flipped = bytes.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 0x55;
    let e = Bundle::from_bytes(&flipped).unwrap_err();
    assert!(e.contains("damaged"), "{e}");
    let e = Bundle::from_bytes(&bytes[..6]).unwrap_err();
    assert!(e.contains("too short"), "{e}");
    let e = Bundle::from_bytes(b"GDSYwhatever, not ours").unwrap_err();
    assert!(e.contains("not a pathing report"), "{e}");
    let inputs = Inputs::synthetic(&b.rules_hash).unwrap();
    // Another build.
    let mut other = b.clone();
    other.build = "glasnost 0.0.0 (save format 1, game format 1)".into();
    let e = path_report::analyse(&other, &inputs, &Options::default())
        .err()
        .expect("another build is refused");
    assert!(e.0.contains("--any-build"), "{e}");
    // Other rules: no inputs for them, and the given ones are refused.
    let mut other = b.clone();
    other.rules_hash = "not-these-rules".into();
    assert!(path_report::inputs_for(&other, None).is_err());
    assert!(path_report::analyse(&other, &inputs, &Options::default()).is_err());
    // Another setup.
    let mut other = b.clone();
    other.setup_hash = "0".repeat(64);
    let e = path_report::analyse(&other, &inputs, &Options::default())
        .err()
        .expect("another setup is refused");
    assert!(e.0.contains("setup"), "{e}");
    // A capture hash the replay does not give: explained, not reproduced.
    let mut other = b.clone();
    other.capture_hash = "f".repeat(64);
    let a = path_report::analyse(&other, &inputs, &Options::default()).unwrap();
    assert!(!a.reproduced);
    assert!(a.text.contains("NOT reproduced"), "{}", a.text);
}

#[test]
fn the_ring_covers_the_window_and_a_failed_save_says_why() {
    // Without the person's vehicles: they hold the machine's construction
    // vehicle, and its deploy hands them its yard (S-0415 claims 6 and 10,
    // #221), which they destroy, ending the game before the window is full.
    let mut p = start_with(false);
    let window = capture::window_ticks(p.capture.speed);
    let gap = capture::spacing(p.capture.speed);
    step(&mut p, window + gap + 3);
    assert!(p.capture.covered(&p.game) >= window);
    assert!(p.capture.snapshots().count() <= capture::MAX_SNAPSHOTS);
    let (text, b) = capture::save_report(&mut p, false, Look::default(), Some(refuse));
    assert!(b.is_none());
    assert!(text.contains("the disk is full"), "{text}");
    let (text, b) = capture::save_report(&mut p, false, Look::default(), None);
    assert!(b.is_none());
    assert!(text.contains("cannot save"), "{text}");
}

/// The local lane (never in CI; `GLASNOST_GAME_DIR` names the install):
/// a skirmish on the install's first two-player map, every unit of the
/// person's sent to one cell at once (a crowd), a mark, a report saved,
/// and the tool run on it. Writes `report.txt`, `paths.png` and the
/// ring's cost (`ring-cost.txt`) to `local-lane/m8/a4-capture/`
/// (git-ignored): counts, timings, ids and cells only. The report file
/// itself (a save of the install's game) is deleted.
#[test]
#[ignore = "local lane: needs GLASNOST_GAME_DIR"]
fn lane_capture_on_the_install() {
    use std::time::Instant;
    let Some(dir) = std::env::var_os(glasnost_tools::local_lane::GAME_DIR_VAR) else {
        eprintln!("skipped: GLASNOST_GAME_DIR is not set (local-only lane)");
        return;
    };
    let dir = std::path::PathBuf::from(dir);
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let out = root.join("local-lane/m8/a4-capture");
    std::fs::create_dir_all(&out).unwrap();
    let (game, map_index) = pollster::block_on(async {
        let mut vfs = glasnost_tools::local_lane::mount(&dir)
            .await
            .expect("the install");
        let listings = glasnost_convert::find::find_maps(&vfs).await;
        for (index, listing) in listings.iter().enumerate() {
            let Ok(bytes) = vfs.read(&listing.file).await else {
                continue;
            };
            let hash = glasnost_net::start::content_hash(&bytes);
            let inputs = glasnost_convert::game::load(
                &mut vfs,
                bytes,
                "install".into(),
                glasnost_rules::layers::Layers::REFERENCE,
            )
            .await;
            let (Ok(resolved), Some(tiles)) = (inputs.resolved, inputs.tiles) else {
                continue;
            };
            if glasnost_ai::skirmish::start_cells(&inputs.map).len() != 2 {
                continue;
            }
            let rules = std::sync::Arc::new(glasnost_sim::rules::SimRules::new(
                &resolved.ruleset,
                &resolved.sim_rules_hash,
            ));
            let countries: Vec<String> = rules
                .country_names
                .iter()
                .zip(&rules.countries)
                .filter(|(n, c)| !c.passive && *n != "Neutral" && *n != "Special")
                .map(|(n, _)| n.clone())
                .collect();
            let players = [
                Player {
                    name: "Person".into(),
                    country: countries[0].clone(),
                    ..Default::default()
                },
                Player {
                    name: "Machine".into(),
                    country: countries[1 % countries.len()].clone(),
                    ai: true,
                    ..Default::default()
                },
            ];
            let s = setup::skirmish(&rules, &players, Settings::default(), 10, 3);
            let g = Game::new(rules, &inputs.map, &hash, std::sync::Arc::new(tiles), s)
                .expect("the skirmish loads");
            return (g, index);
        }
        panic!("no two-player map in the install");
    });
    let local = glasnost_sim::world::HouseId(0);
    let mut p = Play::new(game, Some(local));
    let speed = p.capture.speed;
    // Play, timing every tick's ring work, with and without a snapshot.
    let mut ring_ns: Vec<u128> = Vec::new();
    let mut snap_ns: Vec<u128> = Vec::new();
    let mut tick_ns: u128 = 0;
    let mut ticks = 0u32;
    let mut play = |p: &mut Play, n: i32| {
        for _ in 0..n {
            let t = Instant::now();
            p.game.step();
            tick_ns += t.elapsed().as_nanos();
            ticks += 1;
            let t = Instant::now();
            let took = p.capture.after_tick(&p.game);
            let e = t.elapsed().as_nanos();
            ring_ns.push(e);
            if took {
                snap_ns.push(e);
            }
        }
    };
    // Long enough for the ring to take and drop snapshots: a window and two
    // spacings.
    play(
        &mut p,
        capture::window_ticks(speed) + 2 * capture::spacing(speed),
    );
    let units = mobile(&p);
    assert!(!units.is_empty(), "the person has units");
    let first = p.game.world.objects[&units[0]].pos.cell();
    let goal = glasnost_map::CellXY::new(first.x + 12, first.y + 4);
    p.selection = units.clone();
    let orders: Vec<Order> = units
        .iter()
        .map(|&actor| Order::Behaviour {
            actor,
            behaviour: Behaviour::Move,
            attack_move: false,
            target: None,
            dest: Some(Target::Cell(goal)),
        })
        .collect();
    let taken = p.issue(orders);
    play(&mut p, 150);
    let mark = p.game.world.tick;
    p.capture.mark(mark);
    play(&mut p, 150);
    let look = Look {
        local: Some(0),
        selection: p.selection.iter().map(|o| o.0).collect(),
        speed,
        ..Default::default()
    };
    let t = Instant::now();
    let (_, b) = capture::save_report(&mut p, false, look, Some(save_test));
    let b = b.expect("a report");
    let bytes = b.to_bytes();
    let save_ms = t.elapsed().as_millis();
    let file = out.join(b.file_name(1));
    std::fs::write(&file, &bytes).unwrap();
    let t = Instant::now();
    let o = Options {
        file: file.clone(),
        out: Some(out.clone()),
        tick: Some(mark),
        ..Default::default()
    };
    let (a, _) = path_report::run(&o, Some(&dir)).expect("the tool runs");
    let tool_ms = t.elapsed().as_millis();
    let ring_total: u128 = ring_ns.iter().sum();
    let snap_max = snap_ns.iter().max().copied().unwrap_or(0);
    let snap_mean = snap_ns.iter().sum::<u128>() / (snap_ns.len().max(1) as u128);
    let ms = |ns: u128| ns as f64 / 1e6;
    let cost = format!(
        "map index {map_index}; speed index {speed}; window {} ticks, a snapshot every {} ticks\n\
         ticks played {ticks}; mean tick {:.3} ms\n\
         snapshots taken {}; a snapshot {:.2} ms mean, {:.2} ms most; the ring {:.4} ms a tick on average\n\
         ring held {} snapshots, {} bytes; covered {} ticks\n\
         orders taken {taken} for {} units; report {} bytes, made in {save_ms} ms; tool {tool_ms} ms; reproduced {}; trace events {}\n",
        capture::window_ticks(speed),
        capture::spacing(speed),
        ms(tick_ns) / f64::from(ticks),
        snap_ns.len(),
        ms(snap_mean),
        ms(snap_max),
        ms(ring_total) / f64::from(ticks),
        p.capture.snapshots().count(),
        p.capture.bytes_held(),
        p.capture.covered(&p.game),
        units.len(),
        bytes.len(),
        a.reproduced,
        a.events,
    );
    std::fs::write(out.join("ring-cost.txt"), &cost).unwrap();
    let _ = std::fs::remove_file(&file);
    eprint!("{cost}");
    assert!(a.reproduced, "the lane's report did not reproduce");
}

#[test]
fn option_reports_verify_the_markers_identity_mode_and_domains_before_stepping() {
    use glasnost_app::game::mod_package::{ModInput, ModSet, load_mod_set, pack};
    use glasnost_sim::mod_options::{ModOptions, Value};

    let dir = std::env::temp_dir().join(format!("glasnost-path-options-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let source = dir.join("source");
    std::fs::create_dir_all(&source).unwrap();
    std::fs::write(source.join("patch.jsonc"), r#"{"schema":1,"mode":"patch"}"#).unwrap();
    let load = |max| {
        let manifest = format!(
            r#"{{"schema":1,"name":"Waves","id":"waves","rules":["patch.jsonc"],
            "options":[{{"key":"count","label":"Count","type":"int","min":0,"max":{max},"step":1,"default":1}}]}}"#
        );
        std::fs::write(source.join("mod.json"), manifest).unwrap();
        let zip = dir.join(format!("waves-{max}.zip"));
        pack::pack(&source, &zip).unwrap();
        load_mod_set(&[ModInput::Zip(zip)]).unwrap()
    };
    let mods = load(4);
    let incompatible = load(2);
    let mut values = mods.option_defaults();
    values.set("waves", "count", Value::Int(3)).unwrap();
    // Give this synthetic rules override its own identity so the bare
    // fixture does not suffice, just as for a local rules-only room.
    let mut inputs = Inputs::synthetic(&fixture::rules().hash).unwrap();
    let patched = mods.rules().lobby_hash(inputs.rules.hash.clone());
    std::sync::Arc::make_mut(&mut inputs.rules).hash = patched;
    let report = |network, choices| {
        let mut setup = fixture::setup(7);
        setup.skirmish.network = network;
        let mut game = Game::new(
            inputs.rules.clone(),
            &fixture::map(),
            "synthetic",
            fixture::catalogue(),
            setup,
        )
        .unwrap();
        game.set_mod_options(choices).unwrap();
        let mut play = Play::new(game, None);
        step(&mut play, 8);
        play.capture
            .bundle(&play.game, network, Look::default())
            .unwrap()
    };
    let check = |b: &Bundle, set: Option<&ModSet>| {
        path_report::analyse_with_mods(b, &inputs, &Options::default(), set)
    };
    let private = report(true, ModOptions::default());
    assert!(path_report::inputs_for(&private, None).is_err());
    assert!(check(&private, Some(&mods)).unwrap().reproduced);
    let local = report(false, ModOptions::default());
    assert!(check(&local, Some(&mods)).is_err());
    let mut wrong_mode = private.clone();
    wrong_mode.network = false;
    assert!(check(&wrong_mode, None).is_err());

    let shared = report(true, values.clone());
    assert!(check(&shared, Some(&mods)).unwrap().reproduced);
    assert!(check(&shared, Some(&incompatible)).is_err());
    assert!(check(&shared, None).is_err());
    assert!(
        check(&report(false, values), Some(&mods))
            .unwrap()
            .reproduced
    );
    let mut wrong_setup = shared.clone();
    assert_ne!(shared.setup_hash, private.setup_hash);
    wrong_setup.setup_hash.clone_from(&private.setup_hash);
    assert!(check(&wrong_setup, Some(&mods)).is_err());

    // Flip just the enclosing game's marker, leaving the replay untouched.
    for original in [&private, &shared] {
        let mut changed = original.clone();
        let (version, tail) = postcard::take_from_bytes::<u32>(&original.snapshot).unwrap();
        changed.snapshot = postcard::to_allocvec(&(version ^ (1 << 28))).unwrap();
        changed.snapshot.extend_from_slice(tail);
        assert!(check(&changed, Some(&mods)).is_err());
    }
    let mut changed = shared;
    let tag = b":mod-options-v1:";
    let pos = changed
        .snapshot
        .windows(tag.len())
        .position(|w| w == tag)
        .unwrap()
        + tag.len();
    changed.snapshot[pos] = if changed.snapshot[pos] == b'0' {
        b'1'
    } else {
        b'0'
    };
    assert!(check(&changed, Some(&mods)).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}
