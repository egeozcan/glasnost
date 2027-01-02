//! The AI tournament (#449) on the synthetic fixture: the same options give
//! the same report however many threads ran, and each game's replay plays
//! the game again.

use glasnost_ai::game::Game;
use glasnost_sim::save::Replay;
use glasnost_sim::world::{AiDifficulty, AiSeat};
use glasnost_tools::ai_tournament::{self, GameResult, Options};

mod linked_mods;

fn options(threads: usize, out: &std::path::Path) -> Options {
    Options {
        game: "fixture".into(),
        lua: None,
        entrants: [AiDifficulty::Easy, AiDifficulty::Hard]
            .into_iter()
            .map(|difficulty| AiSeat {
                script: AiSeat::DEFAULT_SCRIPT,
                difficulty,
            })
            .collect(),
        seeds: vec![3],
        maps: vec![0],
        sides: None,
        units: 0,
        ticks: 600,
        threads,
        out: out.to_string_lossy().into_owned(),
        ..Options::default()
    }
}

#[test]
fn the_same_options_give_the_same_report() {
    let dir = std::env::temp_dir().join(format!("glasnost-ai-tournament-{}", std::process::id()));
    let one = ai_tournament::run(&options(1, &dir.join("one")), None).expect("runs");
    let two = ai_tournament::run(&options(2, &dir.join("two")), None).expect("runs");
    let again = ai_tournament::run(&options(2, &dir.join("again")), None).expect("runs");
    assert_eq!(one, two);
    assert_eq!(two, again);
    assert!(one.contains("easy") && one.contains("hard"), "{one}");
    assert!(!one.contains("failed:"), "{one}");
    // Two entrants: one pair, two starts, two sides.
    let games = ai_tournament::jobs(&options(1, &dir), 1);
    assert_eq!(games.len(), 4);
    let written = std::fs::read_to_string(dir.join("one").join("report.txt")).expect("report");
    assert_eq!(written, one);
    // Each replay plays its game again to the same hash, with the choices.
    let grounds = ai_tournament::fixture_grounds();
    for (n, job) in games.iter().enumerate() {
        let played = ai_tournament::play(&options(1, &dir), &grounds[0], *job).expect("plays");
        let bytes = std::fs::read(dir.join("one/replays").join(format!("game-{n:03}.replay")))
            .expect("replay");
        assert_eq!(bytes, played.replay);
        let replay = Replay::from_bytes(&bytes).expect("reads");
        let o = options(1, &dir);
        assert_eq!(replay.setup.ai, vec![o.entrants[job.a], o.entrants[job.b]]);
        let g = &grounds[0];
        let again = Game::run_replay(&replay, g.rules.clone(), &g.map, g.tiles.clone(), |_| {})
            .expect("replays");
        assert_eq!(&again.state_hash()[..16], played.hash);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The per-game hashes of a report, by game number (failed games have
/// none).
fn report_hashes(report: &str) -> std::collections::BTreeMap<usize, String> {
    report
        .lines()
        .filter_map(|l| {
            let (n, rest) = l.trim_start().split_once(' ')?;
            let n: usize = n.parse().ok()?;
            let (_, hash) = rest.rsplit_once(", hash ")?;
            Some((n, hash.trim().to_owned()))
        })
        .collect()
}

#[test]
fn both_replay_commands_explain_the_missing_gameplay_programs() {
    use glasnost_ai::{fixture, gameplay};

    for with_ai in [false, true] {
        let mut setup = fixture::setup(193);
        for house in &mut setup.houses {
            house.ai = with_ai;
        }
        let mut game = Game::new(
            fixture::rules(),
            &fixture::map(),
            "map-0123456789abcdef",
            fixture::catalogue(),
            setup,
        )
        .unwrap();
        let program =
            gameplay::Program::compile("memory.started = true", &["start"], None, false).unwrap();
        game.set_gameplay_scripts(&[program]).unwrap();
        game.step();
        let rep = game.replay();
        let error = glasnost_tools::headless::replay(rep).unwrap_err();
        assert!(error.contains("original mod's gameplay scripts"), "{error}");
        assert_eq!(
            ai_tournament::replay(&rep.to_bytes(), None).unwrap_err(),
            error
        );
    }
}

/// `glasnost-headless ai-replay FILE`, without a game dir: its exit code
/// and its standard output.
fn ai_replay(file: &std::path::Path) -> (Option<i32>, String) {
    let out = std::process::Command::new(env!("CARGO_BIN_EXE_glasnost-headless"))
        .arg("ai-replay")
        .arg(file)
        .env_remove("GLASNOST_GAME_DIR")
        .output()
        .expect("glasnost-headless runs");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    )
}

// design: own AI (#466): the tournament names a command that plays its replays: `glasnost-headless ai-replay FILE` picks the fixture ground from the replay, reruns the saved AI seats and reaches the report's final hash
#[test]
fn the_named_replay_command_plays_a_tournament_replay_to_the_reported_hash() {
    let dir =
        std::env::temp_dir().join(format!("glasnost-ai-tournament-466-{}", std::process::id()));
    let mut o = options(2, &dir);
    // Both fixture grounds, so the command has to pick the right one.
    o.maps = vec![1, 0];
    let report = ai_tournament::run(&o, None).expect("runs");
    assert!(
        report.contains("glasnost-headless ai-replay"),
        "the report names the replay command:\n{report}"
    );
    let hashes = report_hashes(&report);
    assert_eq!(hashes.len(), 8, "{report}");
    for (n, hash) in &hashes {
        let file = dir.join("replays").join(format!("game-{n:03}.replay"));
        let (code, out) = ai_replay(&file);
        assert_eq!(code, Some(0), "game {n}: {out}");
        assert!(
            out.contains(&format!("hash {hash}")),
            "game {n}: the replay ends on the report's hash {hash}:\n{out}"
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

/// The file names in `dir`, sorted.
fn names_in(dir: &std::path::Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .expect("a folder")
        .map(|e| {
            e.expect("an entry")
                .file_name()
                .to_string_lossy()
                .into_owned()
        })
        .collect();
    v.sort();
    v
}

/// The user's own files in a reused replays folder: none is a managed
/// `game-NNN.replay`.
const USER_FILES: [&str; 3] = ["notes.txt", "game-best.replay", "my-game-001.replay"];

/// `game-000.replay` … for these game numbers, then the user's files,
/// sorted.
fn expected(games: &[usize]) -> Vec<String> {
    let mut v: Vec<String> = games
        .iter()
        .map(|n| format!("game-{n:03}.replay"))
        .chain(USER_FILES.iter().map(|s| (*s).to_owned()))
        .collect();
    v.sort();
    v
}

// design: own AI (#470): a reused output folder holds exactly the replays of the current report's successful games; the user's other files stay
#[test]
fn a_reused_output_folder_keeps_only_this_runs_replays() {
    let dir = std::env::temp_dir().join(format!(
        "glasnost-ai-tournament-470a-{}",
        std::process::id()
    ));
    let replays = dir.join("replays");
    std::fs::create_dir_all(&replays).expect("a folder");
    for f in USER_FILES {
        std::fs::write(replays.join(f), b"mine").expect("a user file");
    }
    let mut o = options(2, &dir);
    // Two seeds: 8 games.
    o.seeds = vec![3, 4];
    let first = ai_tournament::run(&o, None).expect("runs");
    assert_eq!(report_hashes(&first).len(), 8, "{first}");
    assert_eq!(names_in(&replays), expected(&[0, 1, 2, 3, 4, 5, 6, 7]));
    // One seed into the same folder: 4 games.
    o.seeds = vec![3];
    let second = ai_tournament::run(&o, None).expect("runs");
    assert_eq!(report_hashes(&second).len(), 4, "{second}");
    assert_eq!(names_in(&replays), expected(&[0, 1, 2, 3]));
    for f in USER_FILES {
        assert_eq!(std::fs::read(replays.join(f)).expect("kept"), b"mine");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// design: own AI (#470): a game that fails in a rerun leaves no replay at its number, even where an earlier run's game of that number succeeded
#[test]
fn a_failed_game_leaves_no_replay_at_an_earlier_successful_number() {
    let dir = std::env::temp_dir().join(format!(
        "glasnost-ai-tournament-470b-{}",
        std::process::id()
    ));
    let replays = dir.join("replays");
    let o = options(2, &dir);
    let mut grounds = ai_tournament::fixture_grounds();
    let first = ai_tournament::run_on(&o, &grounds).expect("runs");
    assert_eq!(report_hashes(&first).len(), 8, "{first}");
    let all: Vec<String> = (0..8).map(|n| format!("game-{n:03}.replay")).collect();
    assert_eq!(names_in(&replays), all);
    // The second ground's games now fail: its countries are unknown.
    grounds[1].countries = ["Nowhere".into(), "Nowhere".into()];
    let second = ai_tournament::run_on(&o, &grounds).expect("runs");
    assert_eq!(second.matches("failed:").count(), 4, "{second}");
    assert_eq!(report_hashes(&second).len(), 4, "{second}");
    assert_eq!(names_in(&replays), all[..4]);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn the_ratings_follow_the_games_in_order() {
    // Nothing played: everyone at the start.
    assert_eq!(
        ai_tournament::ratings(3, &[]),
        vec![ai_tournament::START_RATING; 3]
    );
    assert_eq!(ai_tournament::by_worth([300, 200]), GameResult::A);
    assert_eq!(ai_tournament::by_worth([299, 200]), GameResult::Draw);
    assert_eq!(ai_tournament::by_worth([200, 300]), GameResult::B);
    assert_eq!(ai_tournament::by_worth([0, 0]), GameResult::Draw);
    assert_eq!(ai_tournament::by_worth([1, 0]), GameResult::A);
}

// design: own AI (#474, #449): the house order (which entrant is house 0, and so on which think phase) is balanced on its own: for every pair, ground and seed, each entrant plays each house, each start and each country in two of the four games, and every two of the three meet in each of their four combinations once
#[test]
fn each_pair_plays_both_house_orders_independently_of_start_and_country() {
    let mut o = options(1, &std::env::temp_dir());
    o.entrants.push(AiSeat::DEFAULT);
    o.seeds = vec![1, 2];
    let jobs = ai_tournament::jobs(&o, 2);
    assert_eq!(
        jobs.len(),
        2 * 2 * 3 * 4,
        "four games per pair, ground and seed"
    );
    for ground in 0..2 {
        for &seed in &o.seeds {
            for p in 0..3 {
                for q in p + 1..3 {
                    // Entrant p's (house, start, country) in each game of the pair.
                    let seen: Vec<[u8; 3]> = jobs
                        .iter()
                        .filter(|j| j.ground == ground && j.seed == seed)
                        .filter(|j| (j.a, j.b) == (p, q) || (j.a, j.b) == (q, p))
                        .map(|j| {
                            let house0 = j.a == p;
                            let flip = |x: bool| u8::from(if house0 { x } else { !x });
                            [u8::from(!house0), flip(j.swap_start), flip(j.swap_side)]
                        })
                        .collect();
                    assert_eq!(seen.len(), 4, "{p} v {q}: {seen:?}");
                    for (x, y) in [(0, 1), (0, 2), (1, 2)] {
                        let mut combos: Vec<(u8, u8)> = seen.iter().map(|s| (s[x], s[y])).collect();
                        combos.sort_unstable();
                        assert_eq!(
                            combos,
                            vec![(0, 0), (0, 1), (1, 0), (1, 1)],
                            "{p} v {q} on ground {ground} seed {seed}: {seen:?}"
                        );
                    }
                }
            }
        }
    }
}

// design: own AI (#474): a game with the later-listed entrant in house 0 is credited to the entrants as they sat: its win raises that entrant, in the Elo and in the report's table
#[test]
fn a_game_is_credited_to_the_entrant_in_each_house() {
    // Entrant 1 in house 0 beats entrant 0 in house 1.
    let games = vec![played(1, 0, 1, GameResult::A)];
    let r = ai_tournament::ratings(2, &games);
    assert!(r[1] > r[0], "{r:?}");
    let o = options(1, &std::env::temp_dir());
    let results: Vec<Result<ai_tournament::Played, String>> = games.into_iter().map(Ok).collect();
    let report = ai_tournament::report(&o, &ai_tournament::fixture_grounds(), &results);
    let row = |name: &str| {
        report
            .lines()
            .find(|l| l.starts_with(name))
            .unwrap_or_else(|| panic!("no row for {name} in\n{report}"))
            .split_whitespace()
            .skip(2)
            .take(4)
            .collect::<Vec<_>>()
    };
    // games, won, drawn, lost
    assert_eq!(row("default:hard"), vec!["1", "1", "0", "0"], "{report}");
    assert_eq!(row("default:easy"), vec!["1", "0", "0", "1"], "{report}");
}

#[test]
fn the_options_parse() {
    let words: Vec<String> = [
        "entrants=default:easy,default",
        "seeds=2-4",
        "maps=0,1",
        "ticks=90",
    ]
    .into_iter()
    .map(String::from)
    .collect();
    let o = Options::parse(&words).expect("parses");
    assert_eq!(o.entrants.len(), 2);
    assert_eq!(o.entrants[1], AiSeat::DEFAULT);
    assert_eq!(o.seeds, vec![2, 3, 4]);
    assert_eq!(o.maps, vec![0, 1]);
    assert_eq!(o.units, 0);
    assert!(Options::parse(&["units=-1".to_owned()]).is_err());
    assert!(Options::parse(&["entrants=default".to_owned()]).is_err());
    assert!(Options::parse(&["entrants=nobody:easy,default".to_owned()]).is_err());
}

#[test]
fn starting_units_reach_the_game_and_its_replay() {
    let o = Options::parse(&["units=4".into(), "ticks=90".into()]).unwrap();
    let grounds = ai_tournament::fixture_grounds();
    let job = ai_tournament::jobs(&o, 1)[0];
    let played = ai_tournament::play(&o, &grounds[0], job).unwrap();
    let replay = Replay::from_bytes(&played.replay).unwrap();
    assert_eq!(replay.setup.unit_count, 4);
    let report = ai_tournament::report(&o, &grounds, &[Ok(played)]);
    assert!(report.contains("Starting units setting for both houses: 4"));
}

/// A game of house 0's entrant `a` against house 1's `b` on seed `seed`.
fn played(a: usize, b: usize, seed: u32, result: GameResult) -> ai_tournament::Played {
    ai_tournament::Played {
        job: ai_tournament::Job {
            ground: 0,
            seed,
            a,
            b,
            swap_start: false,
            swap_side: false,
        },
        result,
        over: true,
        // nocite: test data of our own
        ticks: 1,
        worth: [0, 0],
        hash: String::new(),
        replay: Vec::new(),
    }
}

/// Games whose table Elo depends on their order.
fn some_games() -> Vec<ai_tournament::Played> {
    // nocite: test data of our own
    vec![
        played(0, 1, 1, GameResult::A),
        played(0, 1, 2, GameResult::A),
        played(1, 2, 3, GameResult::B),
        played(0, 2, 4, GameResult::Draw),
        played(0, 1, 5, GameResult::B),
        played(1, 2, 6, GameResult::A),
        played(0, 2, 7, GameResult::B),
    ]
}

// design: own AI (#449): the order-free Elo is the mean final Elo over seeded shuffles of the games, so the same games give the same ratings in whatever order they come; one game has one order and gives the table's Elo; the ratings still sum to the start times the entrants
#[test]
fn the_order_free_ratings_do_not_depend_on_the_games_order() {
    let games = some_games();
    let mut reversed = games.clone();
    reversed.reverse();
    assert_ne!(
        ai_tournament::ratings(3, &games),
        ai_tournament::ratings(3, &reversed),
        "the table's Elo depends on the order of these games"
    );
    let free = ai_tournament::order_free_ratings(3, &games);
    assert_eq!(free, ai_tournament::order_free_ratings(3, &games));
    assert_eq!(free, ai_tournament::order_free_ratings(3, &reversed));
    let sum: f64 = free.iter().sum();
    // nocite: test data of our own (a rounding margin)
    assert!(
        (sum - 3.0 * ai_tournament::START_RATING).abs() < 1e-6,
        "{free:?}"
    );
    assert_eq!(
        ai_tournament::order_free_ratings(2, &games[..1]),
        ai_tournament::ratings(2, &games[..1])
    );
    assert_eq!(
        ai_tournament::order_free_ratings(3, &[]),
        vec![ai_tournament::START_RATING; 3]
    );
}

// design: own AI (#449): the report gives the order-free Elo on a line of its own after the table, each entrant in the table's order
#[test]
fn the_report_gives_the_order_free_ratings() {
    let dir = std::env::temp_dir();
    let mut o = options(1, &dir);
    o.entrants.push(AiSeat::DEFAULT);
    let games = some_games();
    let results: Vec<Result<ai_tournament::Played, String>> =
        games.iter().cloned().map(Ok).collect();
    let report = ai_tournament::report(&o, &ai_tournament::fixture_grounds(), &results);
    let free = ai_tournament::order_free_ratings(3, &games);
    let line = report
        .lines()
        .find(|l| l.starts_with("order-free Elo"))
        .unwrap_or_else(|| panic!("no order-free line in\n{report}"));
    for (i, r) in free.iter().enumerate() {
        let name = ai_tournament::entrant_name(o.entrants[i]);
        assert!(line.contains(&format!("{name} {r:.1}")), "{line}");
    }
}

#[test]
fn tournament_and_replay_report_the_tick_of_the_failed_decision() {
    let source = "if game.tick == 30 then order.stop({}) end";
    let mut o = Options::parse(&["entrants=lua,default".into(), "ticks=90".into()]).unwrap();
    let program = glasnost_ai::lua::Program::compile(source).unwrap();
    o.lua = Some(program.clone());
    let g = &ai_tournament::fixture_grounds()[0];
    let job = ai_tournament::jobs(&o, 1)[0];
    let live = ai_tournament::play(&o, g, job).unwrap_err();

    // A client match can continue after a Lua seat has stopped.
    let mut setup = glasnost_ai::fixture::setup(1);
    setup.ai = o.entrants;
    let mut game = Game::new(g.rules.clone(), &g.map, &g.name, g.tiles.clone(), setup).unwrap();
    game.set_lua_program(&program).unwrap();
    for _ in 0..90 {
        game.step();
    }
    let bytes = game.replay().to_bytes();
    let replayed = ai_tournament::replay_with_lua(&bytes, None, Some(&program)).unwrap_err();
    assert_eq!(live, replayed);
    assert!(live.contains("house 0 at tick 30:"), "{live}");
}

#[test]
fn edit_tide_and_rerun_with_the_same_executable() {
    use glasnost_sim::orders::Order;

    let dir = std::env::temp_dir().join(format!("glasnost-tide-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("bot.lua");
    let args = [
        "entrants=lua:hard,default".into(),
        "ticks=90".into(),
        format!("lua={}", path.display()),
    ];
    let load = |source: &str| {
        std::fs::write(&path, source).unwrap();
        Options::parse(&args)
    };
    let tide = include_str!("../../deterministic/ai/src/lua/tide.lua");
    let a = load(tide).unwrap();
    let b = load(&tide.replace("order.deploy(mcv)", "order.stop(mcv)")).unwrap();
    let ground = &ai_tournament::fixture_grounds()[0];
    let job = ai_tournament::jobs(&a, 1)[0];
    let one = ai_tournament::play(&a, ground, job).unwrap();
    let two = ai_tournament::play(&b, ground, job).unwrap();
    assert_ne!(one.hash, two.hash);
    let deployed = |o: &Options| {
        let map = &glasnost_ai::fixture::map();
        let mut setup = glasnost_ai::fixture::setup(1);
        setup.ai = o.entrants.clone();
        let mut game = Game::new(
            ground.rules.clone(),
            map,
            "test",
            ground.tiles.clone(),
            setup,
        )
        .unwrap();
        game.set_lua_program(o.lua.as_ref().unwrap()).unwrap();
        let mut seen = false;
        for _ in 0..90 {
            game.step_observing(|w| {
                seen |= w.houses[0]
                    .pending
                    .iter()
                    .any(|o| matches!(o, Order::Deploy { .. }));
            });
        }
        seen
    };
    assert!(deployed(&a));
    assert!(!deployed(&b));
    assert!(ai_tournament::replay(&two.replay, None).is_err());
    let report = ai_tournament::replay_with_lua(&two.replay, None, b.lua.as_ref()).unwrap();
    assert!(report.contains(&two.hash));
    let broken = load("order.stop({})").unwrap();
    let error = ai_tournament::play(&broken, ground, job).unwrap_err();
    assert!(error.contains("invalid order arguments"), "{error}");
    assert!(load("local broken =").unwrap_err().contains("line"));
    assert!(load(&" ".repeat(glasnost_ai::lua::SOURCE_LIMIT + 1)).is_err());
    std::fs::write(&path, [0xff]).unwrap();
    assert!(Options::parse(&args).is_err());
    assert!(glasnost_app::game::load_lua_ai(dir.to_str().unwrap()).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn tournament_and_ai_replay_support_mod_and_mod_dir_with_gameplay_and_named_ais() {
    let dir = std::env::temp_dir().join(format!("glasnost-ai-mod-cli-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mod_dir = dir.join("unpacked");
    let out_dir = dir.join("out");
    std::fs::create_dir_all(&mod_dir).unwrap();
    std::fs::write(
        mod_dir.join("mod.json"),
        r#"{
            "schema": 1,
            "name": "HeadlessMod",
            "ais": [{"name": "Sleeper", "file": "sleeper.lua"}],
            "scripts": [{"file": "boost.lua", "events": ["start"], "units": true}]
        }"#,
    )
    .unwrap();
    std::fs::write(
        mod_dir.join("sleeper.lua"),
        "memory.ticks = (memory.ticks or 0) + 1",
    )
    .unwrap();
    std::fs::write(
        mod_dir.join("boost.lua"),
        "if game.units[1] then unit.set_health(game.units[1], 40) end memory.ran = true",
    )
    .unwrap();

    // Pack the same folder to a ZIP so we test both `--mod-dir` and `mod=ZIP` / `--mod`.
    let mod_zip = dir.join("headless.zip");
    glasnost_app::game::mod_package::pack::pack(&mod_dir, &mod_zip).unwrap();

    let args: Vec<String> = vec![
        "--mod-dir".into(),
        mod_dir.to_string_lossy().into_owned(),
        "entrants=Sleeper:normal,default:normal".into(),
        "seeds=1".into(),
        "maps=0".into(),
        "ticks=120".into(),
        "threads=1".into(),
        format!("out={}", out_dir.display()),
    ];
    let opts = Options::parse(&args).unwrap();
    assert!(opts.mods.is_some());
    assert_eq!(opts.entrants[0].script, glasnost_ai::scripts::MOD_ID_BASE);

    let report = ai_tournament::run(&opts, None).unwrap();
    let hashes = report_hashes(&report);
    assert_eq!(hashes.len(), 4, "{report}");

    // Replay game 0 with `--mod ZIP` and with `--mod-dir DIR` via `ai-replay`.
    let replay_file = out_dir.join("replays").join("game-000.replay");
    let replay_bytes = std::fs::read(&replay_file).unwrap();
    // Without the mod, replay fails explaining the missing gameplay scripts.
    assert!(ai_tournament::replay(&replay_bytes, None).is_err());

    for flag in ["--mod", "--mod-dir"] {
        let target = if flag == "--mod" {
            mod_zip.to_string_lossy().into_owned()
        } else {
            mod_dir.to_string_lossy().into_owned()
        };
        let parsed = ai_tournament::parse_replay_args(&[
            replay_file.to_string_lossy().into_owned(),
            flag.into(),
            target.clone(),
        ])
        .unwrap();
        let line = ai_tournament::replay_with_mods(
            &replay_bytes,
            None,
            parsed.lua.as_ref(),
            parsed.mods.as_deref(),
        )
        .unwrap();
        assert!(line.contains(&hashes[&0]), "{flag}: {line}");

        let cli = std::process::Command::new(env!("CARGO_BIN_EXE_glasnost-headless"))
            .args(["ai-replay", replay_file.to_str().unwrap(), flag, &target])
            .env_remove("GLASNOST_GAME_DIR")
            .output()
            .expect("glasnost-headless runs");
        assert!(
            cli.status.success(),
            "stderr={}",
            String::from_utf8_lossy(&cli.stderr)
        );
        let stdout = String::from_utf8_lossy(&cli.stdout);
        assert!(stdout.contains(&hashes[&0]), "{flag} cli: {stdout}");
    }

    // Also verify `mod=ZIP` syntax in `Options::parse` and `parse_replay_args`.
    let mod_eq = Options::parse(&[
        format!("mod={}", mod_zip.display()),
        "entrants=mod1:hard,default:normal".into(),
        "ticks=30".into(),
    ])
    .unwrap();
    assert_eq!(mod_eq.entrants[0].script, glasnost_ai::scripts::MOD_ID_BASE);
    let rep_eq = ai_tournament::parse_replay_args(&[
        replay_file.to_string_lossy().into_owned(),
        format!("mod={}", mod_zip.display()),
    ])
    .unwrap();
    assert!(rep_eq.mods.is_some());

    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn tournament_replay_binds_each_linked_ai_and_gameplay_leaf() {
    let mods = linked_mods::Mods::new("tournament");
    let mut args = mods.record().to_vec();
    args.extend(["entrants=lua,Scout", "ticks=60"].map(String::from));
    let options = Options::parse(&args).unwrap();
    assert_eq!(options.entrants[0].script, glasnost_ai::lua::ID);
    assert_eq!(
        options.entrants[1].script,
        glasnost_ai::scripts::MOD_ID_BASE
    );
    let ground = &ai_tournament::fixture_grounds()[0];
    let job = ai_tournament::jobs(&options, 1)[0];
    let played = ai_tournament::play(&options, ground, job).unwrap();
    let file = mods.root.join("linked.replay");
    std::fs::write(&file, &played.replay).unwrap();
    let parse = |inputs: &[String]| {
        let mut args = vec![file.display().to_string()];
        args.extend_from_slice(inputs);
        ai_tournament::parse_replay_args(&args)
    };
    let replay = |inputs: &[String]| {
        let o = parse(inputs).unwrap();
        ai_tournament::replay_with_mods(&played.replay, None, o.lua.as_ref(), o.mods.as_deref())
    };
    let restore = mods.restore();
    let pinned = mods.pinned();
    for inputs in [&restore, &pinned] {
        let line = replay(inputs).unwrap();
        assert!(line.contains(&played.hash), "{line}");
    }

    let missing = &restore[2..];
    for error in [
        Options::parse(missing).unwrap_err(),
        parse(missing).unwrap_err(),
    ] {
        assert!(error.contains("requires library 'helpers'"), "{error}");
    }
    // The version still matches. Even an edit that leaves the return value
    // unchanged must fail at replay identity, before the first decision.
    for name in ["legacy.lua", "scout.lua", "opening.lua"] {
        let leaf = mods.library.join(name);
        std::fs::write(&leaf, "return 1 -- edited").unwrap();
        let error = replay(&restore).unwrap_err();
        assert!(error.contains("map preview mismatch"), "{name}: {error}");
        std::fs::write(leaf, "return 1").unwrap();
    }
    // The program identities exclude unused modules, but the ZIP pin covers them.
    std::fs::write(mods.library.join("unused.lua"), "return 2").unwrap();
    assert!(replay(&restore).unwrap().contains(&played.hash));
    for error in [
        Options::parse(&pinned).unwrap_err(),
        parse(&pinned).unwrap_err(),
    ] {
        assert!(
            error.contains("SHA-256") && error.contains("helpers"),
            "{error}"
        );
    }
}
