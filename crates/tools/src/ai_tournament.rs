//! The AI tournament (#449): our own tooling, no game behaviour, so no
//! spec applies and the numbers are ours.
//!
//! Entrants are (script, difficulty) pairs of the AI's registry
//! (`glasnost_ai::scripts`). Every pair of entrants meets in a round robin
//! on every ground (map), seed, start assignment (the first entrant on
//! start 0, then on start 1) and side assignment (the first entrant playing
//! the first country, then the second): four games per pair, ground and
//! seed. The first entrant sits in house 0 when its start and country are
//! both the first or both the second, and in house 1 otherwise (#474), so
//! each entrant plays each house twice and house order is balanced against
//! start and against country; four games cannot also separate it from the
//! start-by-country interaction. Each game is a two-house skirmish of AI houses, played until it is
//! over (S-0414) or the tick cap.
//!
//! **The cap and its tiebreak.** A game still running at the cap is decided
//! by worth: the cost field (S-0403 claim 2) summed over each house's live
//! objects on the map. A house whose worth is at least 3/2 of the other's
//! wins; otherwise the game is a draw. A house with worth and an enemy with
//! none wins.
//!
//! **Elo.** Every entrant starts at [`START_RATING`]; the games are taken in
//! their fixed order (ground, seed, pair, start, side; the order they are
//! listed in), and after each one both entrants move by
//! `K · (score − expected)`, with [`K`] fixed, the score 1 for a win, ½ for
//! a draw and 0 for a loss, and the expected score `1 / (1 + 10^((Rb −
//! Ra) / 400))`. The games run on worker threads, each in its own world;
//! the ratings are computed after all of them, in the fixed order, so the
//! same options give the same report however many threads ran.
//!
//! Output: the report (`report.txt`) and each game's replay
//! (`replays/game-NNN.replay`, `glasnost_sim::save::Replay`: the setup with
//! the houses' AI seats, not their orders, so the AI has to play again).
//! [`REPLAY_COMMAND`] (`glasnost-headless ai-replay FILE`, [`replay`])
//! plays one again: it takes the ground from the replay's map name (a
//! fixture ground's name, or `install map N` for the install's map of
//! listing index N, read from `GLASNOST_GAME_DIR`), checks the rules hash,
//! and reruns the saved seats through `Game::run_replay` (#466).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use glasnost_ai::fixture;
use glasnost_ai::game::{Game, MISSION_TAG, MissionOutcome};
use glasnost_ai::lua::{self, Program};
use glasnost_ai::scripts;
use glasnost_app::game::mod_package::{ModInput, ModSet, load_mod_set};
use glasnost_map::Map;
use glasnost_map::terrain::TileCatalogue;
use glasnost_sim::econ::setup::{self, Player, Settings};
use glasnost_sim::econ::{TypeRef, production, victory};
use glasnost_sim::mission::MissionKey;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::save::Replay;
use glasnost_sim::world::{AiDifficulty, AiSeat, HouseId, World};
use sha2::{Digest, Sha256};

/// The usage line.
pub const USAGE: &str = "ai-tournament [game=fixture|install] [entrants=default:easy,default:normal,default:hard] [lua=FILE] [mod=ZIP | --mod ZIP | --mod-dir DIR]... [seeds=1-2] [maps=0|NAME] [sides=A,B] [units=0] [ticks=27000] [threads=2] [out=DIR]";

/// The command that plays a tournament replay again ([`replay`]).
pub const REPLAY_COMMAND: &str = "glasnost-headless ai-replay";

/// The replay command's usage line.
pub const REPLAY_USAGE: &str = "ai-replay FILE [lua=FILE] [mod=ZIP | --mod ZIP | --mod-dir DIR]... (a tournament replay; GLASNOST_GAME_DIR set for an install ground)";

/// The rating every entrant starts at.
// nocite: our own tooling (the usual Elo start)
pub const START_RATING: f64 = 1500.0;

/// The Elo step factor.
// nocite: our own tooling (the usual Elo factor)
pub const K: f64 = 32.0;

/// The worth ratio, as a fraction, that wins a game at the cap.
// nocite: our own tooling (a capped game is a win only for a house clearly ahead)
const CAP_WIN: (i64, i64) = (3, 2);

/// The run's options (`key=value` words).
#[derive(Clone, Debug)]
pub struct Options {
    /// `fixture` (the synthetic skirmish, CI-safe) or `install`.
    pub game: String,
    /// The entrants, in the report's order.
    pub entrants: Vec<AiSeat>,
    /// Optional local program compiled once, shared by every Lua entrant.
    pub lua: Option<Program>,
    /// Optional composed mod set loaded from `mod=`, `--mod`, or `--mod-dir`.
    pub mods: Option<Arc<ModSet>>,
    /// The seeds.
    pub seeds: Vec<u32>,
    /// The grounds: indices of the fixture maps ([`fixture_grounds`]) or of
    /// the install's maps.
    pub maps: Vec<usize>,
    /// Optional packaged mod maps selected by name (matched case-insensitively
    /// against `ModSet::maps()`).
    pub mod_maps: Vec<String>,
    /// The install's pair of sides (their first open countries); none: the
    /// first two sides.
    pub sides: Option<(i32, i32)>,
    /// The skirmish lobby's starting-unit setting for both houses.
    pub units: u8,
    /// The tick cap.
    pub ticks: i32,
    /// Worker threads.
    pub threads: usize,
    /// Output folder.
    pub out: String,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            game: "fixture".into(),
            lua: None,
            mods: None,
            entrants: AiDifficulty::ALL
                .into_iter()
                .map(|difficulty| AiSeat {
                    script: AiSeat::DEFAULT_SCRIPT,
                    difficulty,
                })
                .collect(),
            seeds: vec![1],
            maps: vec![0],
            mod_maps: Vec::new(),
            sides: None,
            units: 0,
            // nocite: our own tooling (a cap long enough for most AI duels to end)
            ticks: 27_000,
            threads: 2,
            out: "local-lane/ai-issues/b9/tournament".into(),
        }
    }
}

/// An entrant's name: `key:difficulty`.
pub fn entrant_name(s: AiSeat) -> String {
    let diff = s.difficulty.name().to_ascii_lowercase();
    if let Some(e) = scripts::entry(s.script) {
        format!("{}:{diff}", e.key)
    } else if let Some(idx) = scripts::mod_ai_index(s.script) {
        format!("mod{}:{diff}", idx + 1)
    } else {
        format!("?:{diff}")
    }
}

/// Parses an entrant: `key:difficulty`, or `key` for normal.
pub fn parse_entrant(w: &str) -> Result<AiSeat, String> {
    parse_entrant_with_mods(w, None)
}

/// Parses an entrant, also accepting `mod1`..`mod16` or a named mod AI from `mods`.
pub fn parse_entrant_with_mods(w: &str, mods: Option<&ModSet>) -> Result<AiSeat, String> {
    let (key, level) = w.split_once(':').unwrap_or((w, "normal"));
    let difficulty =
        AiDifficulty::parse(level).ok_or_else(|| format!("unknown difficulty {level}"))?;
    if let Some(e) = scripts::by_key(key) {
        return Ok(AiSeat {
            script: e.id,
            difficulty,
        });
    }
    if let Some(mods) = mods
        && let Some(idx) = mods
            .ais()
            .iter()
            .position(|(name, _)| name.eq_ignore_ascii_case(key))
    {
        return Ok(AiSeat {
            script: scripts::MOD_ID_BASE + idx as u8,
            difficulty,
        });
    }
    if let Some((_, rest)) = key
        .get(..3)
        .zip(key.get(3..))
        .filter(|(prefix, _)| prefix.eq_ignore_ascii_case("mod"))
        && let Ok(n) = rest.parse::<usize>()
        && (1..=scripts::MAX_MOD_AIS).contains(&n)
    {
        return Ok(AiSeat {
            script: scripts::MOD_ID_BASE + (n - 1) as u8,
            difficulty,
        });
    }
    Err(format!("unknown script {key}"))
}

fn parse_list<T: std::str::FromStr>(v: &str) -> Result<Vec<T>, String> {
    v.split(',')
        .map(|x| x.trim().parse().map_err(|_| format!("bad number {x}")))
        .collect()
}

impl Options {
    /// Parses `key=value` words and `--mod` / `--mod-dir` flags.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut o = Self::default();
        let mut mod_inputs: Vec<ModInput> = Vec::new();
        let mut raw_entrants: Option<String> = None;
        let mut it = args.iter();
        while let Some(a) = it.next() {
            if a == "--mod" {
                let path = it.next().ok_or("--mod needs a value")?;
                mod_inputs.push(ModInput::Zip(path.into()));
                continue;
            }
            if a == "--mod-dir" {
                let path = it.next().ok_or("--mod-dir needs a value")?;
                mod_inputs.push(ModInput::Dir(path.into()));
                continue;
            }
            let Some((k, v)) = a.split_once('=') else {
                return Err(format!("not key=value: {a}"));
            };
            let bad = |_| format!("bad value for {k}: {v}");
            match k {
                "game" => o.game = v.into(),
                "lua" => o.lua = Some(glasnost_app::game::load_lua_ai(v)?),
                "mod" => mod_inputs.push(ModInput::Zip(v.into())),
                "mod-dir" => mod_inputs.push(ModInput::Dir(v.into())),
                "entrants" => raw_entrants = Some(v.to_owned()),
                "seeds" => {
                    o.seeds = match v.split_once('-') {
                        Some((a, b)) => {
                            let (a, b): (u32, u32) =
                                (a.parse().map_err(bad)?, b.parse().map_err(bad)?);
                            (a..=b).collect()
                        }
                        None => parse_list(v)?,
                    };
                }
                "maps" => {
                    o.maps.clear();
                    o.mod_maps.clear();
                    for item in v.split(',').map(str::trim).filter(|s| !s.is_empty()) {
                        if let Ok(idx) = item.parse::<usize>() {
                            o.maps.push(idx);
                        } else {
                            o.mod_maps.push(item.to_owned());
                        }
                    }
                }
                "sides" => {
                    let s: Vec<i32> = parse_list(v)?;
                    let [a, b] = s[..] else {
                        return Err(format!("sides takes two: {v}"));
                    };
                    o.sides = Some((a, b));
                }
                "units" => o.units = v.parse().map_err(bad)?,
                "ticks" => o.ticks = v.parse().map_err(bad)?,
                "threads" => o.threads = v.parse().map_err(bad)?,
                "out" => o.out = v.into(),
                _ => return Err(format!("unknown option {k}")),
            }
        }
        if !mod_inputs.is_empty() {
            o.mods = Some(load_mod_set(&mod_inputs)?);
        }
        if let Some(raw) = raw_entrants {
            o.entrants = raw
                .split(',')
                .map(|w| parse_entrant_with_mods(w, o.mods.as_deref()))
                .collect::<Result<_, _>>()?;
        }
        if o.entrants.len() < 2 {
            return Err("a tournament needs two entrants".into());
        }
        if o.lua.is_some() && !o.entrants.iter().any(|e| e.script == lua::ID) {
            return Err("lua=FILE requires a Lua entrant, e.g. entrants=lua:hard,default".into());
        }
        let mod_ai_count = o.mods.as_deref().map_or(0, |m| m.ais().len());
        for seat in &o.entrants {
            if let Some(idx) = scripts::mod_ai_index(seat.script)
                && idx >= mod_ai_count
            {
                return Err(format!(
                    "named mod AI mod{} requested, but active mods define only {mod_ai_count}",
                    idx + 1
                ));
            }
        }
        if o.seeds.is_empty() || (o.maps.is_empty() && o.mod_maps.is_empty()) {
            return Err("no seed or no map".into());
        }
        Ok(o)
    }
}

/// Parsed arguments for `glasnost-headless ai-replay`.
#[derive(Clone, Debug)]
pub struct ReplayOptions {
    /// Replay file path.
    pub file: String,
    /// Optional explicit Lua strategy (`lua=FILE`).
    pub lua: Option<Program>,
    /// Optional composed mod set (`mod=ZIP`, `--mod ZIP`, `--mod-dir DIR`).
    pub mods: Option<Arc<ModSet>>,
}

/// Parse arguments after `ai-replay`.
pub fn parse_replay_args(args: &[String]) -> Result<ReplayOptions, String> {
    let mut file: Option<String> = None;
    let mut lua: Option<Program> = None;
    let mut mod_inputs: Vec<ModInput> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--mod" => {
                let path = it.next().ok_or("--mod needs a value")?;
                mod_inputs.push(ModInput::Zip(path.into()));
            }
            "--mod-dir" => {
                let path = it.next().ok_or("--mod-dir needs a value")?;
                mod_inputs.push(ModInput::Dir(path.into()));
            }
            "--lua-ai" => {
                let path = it.next().ok_or("--lua-ai needs a value")?;
                lua = Some(glasnost_app::game::load_lua_ai(path)?);
            }
            s if s.starts_with("lua=") => {
                lua = Some(glasnost_app::game::load_lua_ai(&s[4..])?);
            }
            s if s.starts_with("mod=") => {
                mod_inputs.push(ModInput::Zip(s[4..].into()));
            }
            s if s.starts_with("mod-dir=") => {
                mod_inputs.push(ModInput::Dir(s[8..].into()));
            }
            s if !s.starts_with("--") && file.is_none() => {
                file = Some(s.to_owned());
            }
            other => return Err(format!("unknown argument {other}")),
        }
    }
    let file = file.ok_or_else(|| format!("usage: glasnost-headless {REPLAY_USAGE}"))?;
    let mods = if mod_inputs.is_empty() {
        None
    } else {
        Some(load_mod_set(&mod_inputs)?)
    };
    Ok(ReplayOptions { file, lua, mods })
}

/// One ground: the rules, the map and the two countries.
pub struct Ground {
    /// The name the report shows.
    pub name: String,
    /// The rules.
    pub rules: Arc<SimRules>,
    /// The map.
    pub map: Map,
    /// Its tiles.
    pub tiles: Arc<TileCatalogue>,
    /// The two countries the entrants play.
    pub countries: [String; 2],
}

/// The fixture's grounds: the synthetic skirmish's map and its diagonal
/// one (test data of our own).
pub fn fixture_grounds() -> Vec<Ground> {
    let ground = |name: &str, map: Map| Ground {
        name: name.into(),
        rules: fixture::rules(),
        map,
        tiles: fixture::catalogue(),
        countries: ["Alphaland".into(), "Betaland".into()],
    };
    vec![
        ground("synthetic", fixture::map()),
        ground("synthetic-diagonal", fixture::map_diagonal()),
    ]
}

/// One game of the round robin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    /// The ground's place in the options' maps.
    pub ground: usize,
    /// The seed.
    pub seed: u32,
    /// House 0's entrant.
    pub a: usize,
    /// House 1's entrant.
    pub b: usize,
    /// House 0 starts on start 1 (else 0).
    pub swap_start: bool,
    /// House 0 plays the second country (else the first).
    pub swap_side: bool,
}

/// Every game, in the fixed order: ground, seed, pair (`p < q` in the
/// entrants' order), then the first entrant's start and country. The first
/// entrant sits in house `start XOR country` (#474), so over a pair's four
/// games each entrant has each house, start and country twice, and any two
/// of the three come in all four combinations once.
pub fn jobs(o: &Options, grounds: usize) -> Vec<Job> {
    let mut out = Vec::new();
    for ground in 0..grounds {
        for &seed in &o.seeds {
            for p in 0..o.entrants.len() {
                for q in p + 1..o.entrants.len() {
                    for p_start in [false, true] {
                        for p_side in [false, true] {
                            // design: own tooling (#474): a 2^(3-1) design
                            // in house, start and country.
                            let job = if p_start == p_side {
                                Job {
                                    ground,
                                    seed,
                                    a: p,
                                    b: q,
                                    swap_start: p_start,
                                    swap_side: p_side,
                                }
                            } else {
                                Job {
                                    ground,
                                    seed,
                                    a: q,
                                    b: p,
                                    swap_start: !p_start,
                                    swap_side: !p_side,
                                }
                            };
                            out.push(job);
                        }
                    }
                }
            }
        }
    }
    out
}

/// How a game ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GameResult {
    /// House 0's entrant won.
    A,
    /// House 1's entrant won.
    B,
    /// A draw.
    Draw,
}

/// A game's record.
#[derive(Clone, Debug)]
pub struct Played {
    /// The game.
    pub job: Job,
    /// The result.
    pub result: GameResult,
    /// Whether the game ended before the cap.
    pub over: bool,
    /// The ticks run.
    pub ticks: i32,
    /// Each house's worth at the end.
    pub worth: [i64; 2],
    /// The state hash at the end, its first 16 digits.
    pub hash: String,
    /// The replay's bytes.
    pub replay: Vec<u8>,
}

/// A house's worth: the cost field summed over its live objects on the map.
pub fn worth(w: &World, h: HouseId) -> i64 {
    w.objects
        .values()
        .filter(|o| o.owner == Some(h) && o.on_map && o.health > 0)
        .filter(|o| {
            matches!(
                o.kind,
                Kind::Building | Kind::Vehicle | Kind::Infantry | Kind::Aircraft
            )
        })
        .map(|o| {
            i64::from(production::cost_field(
                w,
                TypeRef {
                    kind: o.kind,
                    index: o.type_index,
                },
            ))
        })
        .sum()
}

/// The capped game's result by worth (see the module's tiebreak).
pub fn by_worth(worth: [i64; 2]) -> GameResult {
    let (n, d) = CAP_WIN;
    if worth[0] * d >= worth[1] * n && worth[0] > worth[1] {
        GameResult::A
    } else if worth[1] * d >= worth[0] * n && worth[1] > worth[0] {
        GameResult::B
    } else {
        GameResult::Draw
    }
}

/// Plays one game.
pub fn play(o: &Options, g: &Ground, job: Job) -> Result<Played, String> {
    let (start_a, start_b) = if job.swap_start { (1, 0) } else { (0, 1) };
    let (side_a, side_b) = if job.swap_side { (1, 0) } else { (0, 1) };
    let player = |name: &str, side: usize, start: u32| Player {
        name: name.into(),
        country: g.countries[side].clone(),
        start: Some(start),
        ai: true,
        values: Default::default(),
    };
    let mut s = setup::skirmish(
        &g.rules,
        &[player("A", side_a, start_a), player("B", side_b, start_b)],
        Settings::default(),
        i32::from(o.units),
        job.seed,
    );
    s.ai = vec![o.entrants[job.a], o.entrants[job.b]];
    let mut game = Game::new(g.rules.clone(), &g.map, &g.name, g.tiles.clone(), s)
        .map_err(|e| format!("{e:?}"))?;
    game.set_mod_options(
        o.mods
            .as_deref()
            .map(ModSet::option_defaults)
            .unwrap_or_default(),
    )
    .map_err(|e| e.to_string())?;
    let default_ai = o
        .lua
        .as_ref()
        .or_else(|| o.mods.as_deref().and_then(ModSet::ai));
    let has_default_lua = game.seats().iter().any(|s| s.choice().script == lua::ID);
    let has_named_lua = game
        .seats()
        .iter()
        .any(|s| scripts::mod_ai_index(s.choice().script).is_some());
    let named = if has_named_lua {
        o.mods
            .as_deref()
            .map(ModSet::ai_programs)
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let bind_default = default_ai.filter(|_| has_default_lua);
    if bind_default.is_some() || has_named_lua {
        game.set_lua_programs(bind_default, &named)
            .map_err(|e| e.to_string())?;
    }
    if let Some(scripts) = o
        .mods
        .as_deref()
        .map(ModSet::scripts)
        .filter(|s| !s.is_empty())
    {
        game.set_gameplay_scripts(scripts)
            .map_err(|e| e.to_string())?;
    }
    while glasnost_sim::tick::ticks_run(&game.world) < o.ticks && game.outcome().is_none() {
        game.step();
        check_lua_after_tick(&game)?;
        game.world.effects.clear();
    }
    let end = end_of(&game);
    Ok(Played {
        job,
        result: end.result,
        over: end.over,
        ticks: end.ticks,
        worth: end.worth,
        hash: end.hash[..16].to_owned(),
        replay: game.replay().to_bytes(),
    })
}

/// How a played game stands at its end.
struct End {
    result: GameResult,
    over: bool,
    ticks: i32,
    worth: [i64; 2],
    /// The full state hash.
    hash: String,
}

/// The end of a game: its result (the victory rules', else by worth), the
/// ticks run, the worths and the state hash.
fn end_of(game: &Game) -> End {
    let worth = [
        worth(&game.world, HouseId(0)),
        worth(&game.world, HouseId(1)),
    ];
    let (result, over) = match game.outcome() {
        Some(out) => {
            let winner = out
                .results
                .iter()
                .find(|r| r.1 == victory::Verdict::Win)
                .map(|r| r.0);
            let r = match winner {
                Some(HouseId(0)) => GameResult::A,
                Some(HouseId(1)) => GameResult::B,
                _ => GameResult::Draw,
            };
            (r, true)
        }
        None => (by_worth(worth), false),
    };
    End {
        result,
        over,
        ticks: glasnost_sim::tick::ticks_run(&game.world),
        worth,
        hash: game.state_hash(),
    }
}

/// The ground a tournament replay was played on, from its map name: a
/// fixture ground by its name ([`fixture_grounds`]), or `install map N`,
/// the install's map of listing index N (`dir`, the game dir, needed).
pub fn replay_ground(map: &str, dir: Option<&str>) -> Result<Ground, String> {
    replay_ground_with_mods(map, dir, None)
}

/// Like [`replay_ground`], applying `mods`' rules and searching packaged mod
/// maps by label or content hash.
pub fn replay_ground_with_mods(
    map: &str,
    dir: Option<&str>,
    mods: Option<&ModSet>,
) -> Result<Ground, String> {
    let load_mod_map = |mod_map_name: &str| -> Result<Ground, String> {
        let dir = dir.ok_or_else(|| {
            format!(
                "the replay was played on mod map {map:?}: set GLASNOST_GAME_DIR to the install"
            )
        })?;
        install_grounds_with_mods(
            std::path::Path::new(dir),
            &[],
            &[mod_map_name.to_owned()],
            None,
            mods,
        )?
        .pop()
        .ok_or_else(|| format!("no mod map {map:?}"))
    };
    if let Some(mods) = mods
        && let Some(mod_map) = mods
            .maps()
            .into_iter()
            .find(|m| m.name().eq_ignore_ascii_case(map) || m.hash() == map)
    {
        return load_mod_map(mod_map.name());
    }
    if let Some(m) = map.strip_prefix("install map ") {
        let m: usize = m
            .parse()
            .map_err(|_| format!("not a tournament ground: {map:?}"))?;
        let dir = dir.ok_or_else(|| {
            format!("the replay was played on {map:?}: set GLASNOST_GAME_DIR to the install")
        })?;
        return install_grounds_with_mods(std::path::Path::new(dir), &[m], &[], None, mods)?
            .pop()
            .ok_or_else(|| format!("no map {m}"));
    }
    if let Some(g) = fixture_grounds().into_iter().find(|g| g.name == map) {
        return Ok(g);
    }
    if let Some(mods) = mods
        && let Some(mod_map) = mods.maps().into_iter().find(|m| {
            m.name()
                .strip_prefix("Mod ")
                .is_some_and(|n| n.eq_ignore_ascii_case(map))
        })
    {
        return load_mod_map(mod_map.name());
    }
    Err(format!("not a tournament ground: {map:?}"))
}

/// Plays a tournament replay (its bytes) again (#466): the ground from its
/// map name ([`replay_ground`]), the saved AI seats rerun through
/// `Game::run_replay`. Returns a line in the report's form, ending on the
/// first 16 digits of the state hash, and the full hash on a second line.
pub fn replay(bytes: &[u8], dir: Option<&str>) -> Result<String, String> {
    replay_with_mods(bytes, dir, None, None)
}

// The script saw the tick that just ran. The world counter has already
// advanced except on the final tick (S-0201 claim 1).
fn check_lua_after_tick(game: &Game) -> Result<(), String> {
    if let Some((house, fault)) = game.lua_faults().next() {
        return Err(format!(
            "Lua AI stopped for house {} at tick {}: {fault}",
            house.0,
            glasnost_sim::tick::ticks_run(&game.world) - 1
        ));
    }
    if let Some((index, at, fault)) = game.gameplay_faults().next() {
        return Err(format!(
            "Gameplay script {index} stopped at tick {at}: {fault}"
        ));
    }
    Ok(())
}

/// Play a local tournament replay with an explicitly chosen Lua strategy.
pub fn replay_with_lua(
    bytes: &[u8],
    dir: Option<&str>,
    program: Option<&Program>,
) -> Result<String, String> {
    replay_with_mods(bytes, dir, program, None)
}

fn base_rules_hash(rules_hash: &str) -> &str {
    let base = rules_hash
        .rsplit_once(":gameplay:")
        .map_or(rules_hash, |(id, _)| id);
    let base = base.rsplit_once(MISSION_TAG).map_or(base, |(id, _)| id);
    let base = base
        .rsplit_once(":mod-options-v1:")
        .map_or(base, |(id, _)| id);
    let base = base.rsplit_once(":lua:").map_or(base, |(id, _)| id);
    base.rsplit_once(":luas:").map_or(base, |(id, _)| id)
}

fn format_mission_verdicts(game: &Game) -> String {
    match game.outcome() {
        Some(outcome) => {
            if outcome.results.is_empty() {
                "no houses".into()
            } else {
                outcome
                    .results
                    .iter()
                    .map(|(h, v)| {
                        let label = match v {
                            victory::Verdict::Win => "Win",
                            victory::Verdict::Loss => "Loss",
                        };
                        format!("house {}: {label}", h.0)
                    })
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        None => "unfinished".into(),
    }
}

type LoadedMissionGround = (
    Arc<SimRules>,
    Map,
    Arc<TileCatalogue>,
    Vec<String>,
    glasnost_ui::setup::SetupRules,
);

fn load_mission_install_ground(
    dir: &std::path::Path,
    mods: &ModSet,
    key: &MissionKey,
    rep_map: &str,
    expected_rules_hash: &str,
) -> Result<LoadedMissionGround, String> {
    let raw_map_bytes = mods
        .mission_map_bytes(&key.owner_id, &key.map_name)
        .ok_or_else(|| {
            format!(
                "campaign '{}' map '{}' is missing from the owner ZIP",
                key.owner_id, key.map_name
            )
        })?;
    if Sha256::digest(raw_map_bytes).as_slice() != key.map_sha256.as_slice() {
        return Err(format!(
            "campaign '{}' map '{}' SHA-256 does not match this mission replay",
            key.owner_id, key.map_name
        ));
    }
    let map_bytes = raw_map_bytes.to_vec();
    let origin = format!("Mod {}", key.map_name);
    let actual_map_hash = glasnost_net::start::content_hash(&map_bytes);
    if rep_map != actual_map_hash && rep_map != origin && rep_map != key.map_name {
        return Err(format!(
            "mission replay map {rep_map:?} does not match owner map {:?} ({actual_map_hash})",
            key.map_name
        ));
    }
    pollster::block_on(async {
        let mut vfs = crate::local_lane::mount(dir)
            .await
            .map_err(|e| format!("could not read the install ({:?})", e.kind()))?;
        let base = glasnost_convert::import(
            &mut vfs,
            &glasnost_convert::ImportOptions {
                diagnostics: false,
                ..Default::default()
            },
        )
        .await;
        let base_resolved = glasnost_app::game::RuleFiles::default()
            .resolve_menu(
                (base.tree, base.provenance),
                glasnost_rules::layers::Layers::REFERENCE,
                glasnost_rules::ResolveOptions {
                    render_rules_hash: false,
                },
            )
            .map_err(|e| format!("the base rules did not resolve: {e}"))?;
        let base_sim = SimRules::new(&base_resolved.ruleset, &base_resolved.sim_rules_hash);
        let base_countries =
            glasnost_app::game::install::offered_countries(&base_resolved.ruleset, &base_sim);
        mods.check_target(glasnost_mapgen::Pack::from_countries(&base_countries))?;

        let layers = glasnost_rules::layers::Layers::PLAY_FIXES;
        let loaded = glasnost_convert::game::load_with_rules(
            &mut vfs,
            map_bytes,
            origin,
            layers,
            glasnost_convert::game::LoadOptions::default(),
            mods.rules(),
        )
        .await;
        let inputs = loaded.inputs;
        let resolved = inputs
            .resolved
            .map_err(|e| format!("mission map '{}' rules did not resolve: {e}", key.map_name))?;
        let tiles = inputs
            .tiles
            .ok_or("mission map's theater has no tile catalogue in the install")?;
        let rules = SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash);
        if rules.hash != expected_rules_hash {
            return Err(format!(
                "the install's rules for mission map '{}' hash to {} ({}), the replay expects {expected_rules_hash}",
                key.map_name,
                rules.hash,
                layers.describe()
            ));
        }
        let offered = glasnost_app::game::install::offered_countries(&resolved.ruleset, &rules);
        let mut setup_rules = glasnost_app::game::install::setup_rules(&resolved.ruleset, &rules);
        setup_rules.mod_ais = mods.ais().into_iter().map(|(n, _)| n.to_owned()).collect();
        Ok((
            Arc::new(rules),
            inputs.map,
            Arc::new(tiles),
            offered,
            setup_rules,
        ))
    })
}

fn replay_mission_with_mods(
    rep: &Replay,
    key: &MissionKey,
    dir: Option<&str>,
    program: Option<&Program>,
    mods: Option<&ModSet>,
) -> Result<String, String> {
    key.validate()?;
    if program.is_some() {
        return Err("Campaign mission replays do not allow a loose lua=FILE override.".into());
    }
    let Some(mods) = mods else {
        return Err(
            "This replay is a campaign mission. Supply the exact ordered mod ZIPs with --mod ZIP or --mod-dir DIR."
                .into(),
        );
    };
    if mods.shared_inputs_digest() != key.shared_inputs_digest {
        return Err(
            "The supplied mods do not match the mission replay's exact ordered shared ZIP digest."
                .into(),
        );
    }
    let Some(active) = mods.campaign_by_owner(&key.owner_id) else {
        return Err(format!(
            "Campaign owner '{}' required by this mission replay is not in the supplied mods.",
            key.owner_id
        ));
    };
    if active.campaign.owner_version() != key.owner_version
        || active.package.zip_sha256() != key.owner_zip_sha256
    {
        return Err(format!(
            "Campaign owner '{}' version or ZIP digest does not match this mission replay.",
            key.owner_id
        ));
    }
    let Some(mission) = active.campaign.mission(&key.mission_id) else {
        return Err(format!(
            "Campaign '{}' does not declare mission '{}'.",
            key.owner_id, key.mission_id
        ));
    };
    if mission.map != key.map_name {
        return Err(format!(
            "Campaign '{}' mission '{}' map '{}' disagrees with replay map '{}'.",
            key.owner_id, key.mission_id, mission.map, key.map_name
        ));
    }
    let Some((_, map_meta)) = mods.mission_map_meta(&key.owner_id, &key.map_name) else {
        return Err(format!(
            "Campaign '{}' map '{}' is missing from the owner ZIP.",
            key.owner_id, key.map_name
        ));
    };
    if map_meta.sha256() != key.map_sha256 {
        return Err(format!(
            "Campaign '{}' map '{}' SHA-256 does not match this mission replay.",
            key.owner_id, key.map_name
        ));
    }
    let is_coop = mission.mode == glasnost_app::game::mod_package::campaign::CampaignMode::Coop;
    if rep.setup.skirmish.network != is_coop {
        return Err(
            "Campaign mission replay network mode disagrees with the mission's solo/co-op mode."
                .into(),
        );
    }

    let expected_base = base_rules_hash(&rep.rules_hash);
    let (rules, map, tiles, offered_countries, setup_rules) = if expected_base
        == fixture::rules().hash
    {
        let rules = fixture::rules();
        let offered: Vec<String> = rules
            .country_names
            .iter()
            .enumerate()
            .filter(|(i, _)| rules.countries.get(*i).is_some_and(|c| !c.passive))
            .map(|(_, n)| n.clone())
            .collect();
        let mut setup_rules = glasnost_app::game::install::setup_rules(&fixture::ruleset(), &rules);
        setup_rules.countries = offered.clone();
        setup_rules.mod_ais = mods.ais().into_iter().map(|(n, _)| n.to_owned()).collect();
        let ground = fixture_grounds()
            .into_iter()
            .find(|g| g.name == rep.map)
            .ok_or_else(|| format!("unknown synthetic ground {:?} for mission replay", rep.map))?;
        (rules, ground.map, ground.tiles, offered, setup_rules)
    } else {
        let Some(dir) = dir else {
            return Err(format!(
                "the mission replay was played on mod map {:?}: set GLASNOST_GAME_DIR to the install",
                key.map_name
            ));
        };
        load_mission_install_ground(
            std::path::Path::new(dir),
            mods,
            key,
            &rep.map,
            expected_base,
        )?
    };

    let (opening, meta, built_key) =
        mods.build_mission_opening(&key.owner_id, &key.mission_id, &rules, &offered_countries)?;
    if built_key != *key {
        return Err("Verified mission opening key disagrees with the mission replay's key.".into());
    }
    let rebuilt = crate::desync::build_canonical_mission_setup(
        mods,
        mission,
        map_meta.starts(),
        &setup_rules,
        &rules,
        rep.setup.seed,
        rep.mod_options.clone(),
    )?;
    if rebuilt != rep.setup {
        return Err("Mission replay setup disagrees with the canonical mission setup.".into());
    }
    let launch = mods.launch_programs_for_mission(&key.owner_id, &key.mission_id, &meta)?;
    if launch.scripts.len() != 1 {
        return Err(
            "Campaign mission launch did not resolve to a single mission controller.".into(),
        );
    }
    let has_default_lua = rep
        .setup
        .houses
        .iter()
        .enumerate()
        .any(|(i, h)| h.ai && rep.setup.ai_seat(i).script == lua::ID);
    let has_named_lua = rep
        .setup
        .houses
        .iter()
        .enumerate()
        .any(|(i, h)| h.ai && scripts::mod_ai_index(rep.setup.ai_seat(i).script).is_some());
    let default_ai = mods.ai().filter(|_| has_default_lua);
    let named_ais = if has_named_lua {
        mods.ai_programs()
    } else {
        Vec::new()
    };

    let game = Game::run_mission_replay(
        rep,
        rules,
        &map,
        tiles,
        key.clone(),
        &opening,
        default_ai,
        &named_ais,
        &launch.scripts[0],
        |_| {},
    )
    .map_err(|e| e.to_string())?;
    let summary = match game.mission_outcome_summary() {
        Some(MissionOutcome::Success) => "success",
        Some(MissionOutcome::Failure) => "failure",
        Some(MissionOutcome::Draw) => "draw",
        None => "in-progress",
    };
    let verdicts = format_mission_verdicts(&game);
    let ticks = glasnost_sim::tick::ticks_run(&game.world);
    let hash = game.state_hash();
    Ok(format!(
        "mission {}/{} seed {}: {summary} ({verdicts}) at tick {ticks}, hash {}\nstate hash {hash}\n",
        key.owner_id,
        key.mission_id,
        rep.setup.seed,
        &hash[..16],
    ))
}

/// Play a local tournament replay with an optional explicit Lua strategy and/or
/// a composed [`ModSet`] (rules, default/named mod AIs, gameplay scripts, and
/// packaged mod maps).
pub fn replay_with_mods(
    bytes: &[u8],
    dir: Option<&str>,
    program: Option<&Program>,
    mods: Option<&ModSet>,
) -> Result<String, String> {
    let rep = Replay::from_bytes(bytes).map_err(|e| e.to_string())?;
    crate::headless::check_replay_options(&rep, mods)?;
    if let Some(key) = rep.mission.as_ref() {
        return replay_mission_with_mods(&rep, key, dir, program, mods);
    }
    let mod_scripts = mods.map(ModSet::scripts).unwrap_or(&[]);
    if glasnost_ai::gameplay::required_by(&rep) && mod_scripts.is_empty() {
        crate::headless::check_replay_scripts(&rep)?;
    }
    if !rep.setup.houses.iter().any(|h| h.ai) {
        return Err("the replay has no AI house: play it with glasnost-headless replay".into());
    }
    let g = replay_ground_with_mods(&rep.map, dir, mods)?;
    let has_default_lua = rep
        .setup
        .houses
        .iter()
        .enumerate()
        .any(|(i, h)| h.ai && rep.setup.ai_seat(i).script == lua::ID);
    let has_named_lua = rep
        .setup
        .houses
        .iter()
        .enumerate()
        .any(|(i, h)| h.ai && scripts::mod_ai_index(rep.setup.ai_seat(i).script).is_some());
    let default_ai = program
        .or_else(|| mods.and_then(ModSet::ai))
        .filter(|_| has_default_lua);
    let named_ais = if has_named_lua {
        mods.map(ModSet::ai_programs).unwrap_or_default()
    } else {
        Vec::new()
    };
    let scripts = if glasnost_ai::gameplay::required_by(&rep) {
        mod_scripts
    } else {
        &[]
    };
    // A replay can continue long after a seat stopped. Retain the
    // first fault with its original decision tick.
    let mut lua_result = Ok(());
    let observe = |game: &Game| {
        if lua_result.is_ok() {
            lua_result = check_lua_after_tick(game);
        }
    };
    let game = Game::run_replay_with_all_scripts(
        &rep,
        g.rules,
        &g.map,
        g.tiles,
        default_ai,
        &named_ais,
        scripts,
        observe,
    )
    .map_err(|e| match e {
        glasnost_sim::save::SaveError::RulesMismatch { .. } if dir.is_some() => format!(
            "{e} (an install ground's rules depend on GLASNOST_PLAY_FIXES: set it as the tournament had it)"
        ),
        e => e.to_string(),
    })?;
    lua_result?;
    let end = end_of(&game);
    let res = match end.result {
        GameResult::A => "house 0",
        GameResult::B => "house 1",
        GameResult::Draw => "draw",
    };
    Ok(format!(
        "{} seed {} {} v {}: {res} {} at tick {}, worth {} v {}, hash {}\nstate hash {}\n",
        rep.map,
        rep.setup.seed,
        entrant_name(rep.setup.ai_seat(0)),
        entrant_name(rep.setup.ai_seat(1)),
        if end.over { "(over)" } else { "(cap)" },
        end.ticks,
        end.worth[0],
        end.worth[1],
        &end.hash[..16],
        end.hash
    ))
}

/// Plays every job on `o.threads` worker threads; the results in job
/// order.
pub fn play_all(o: &Options, grounds: &[Ground], jobs: &[Job]) -> Vec<Result<Played, String>> {
    let next = AtomicUsize::new(0);
    type Slot = std::sync::Mutex<Option<Result<Played, String>>>;
    let results: Vec<Slot> = jobs.iter().map(|_| std::sync::Mutex::new(None)).collect();
    std::thread::scope(|s| {
        for _ in 0..o.threads.max(1) {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(&job) = jobs.get(i) else { break };
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        play(o, &grounds[job.ground], job)
                    }))
                    .unwrap_or_else(|_| Err("panic".into()));
                    if let Ok(mut slot) = results[i].lock() {
                        *slot = Some(r);
                    }
                }
            });
        }
    });
    results
        .into_iter()
        .map(|m| {
            m.into_inner()
                .ok()
                .flatten()
                .unwrap_or_else(|| Err("not run".into()))
        })
        .collect()
}

/// The ratings after `games`, in their order (see the module's Elo).
pub fn ratings(entrants: usize, games: &[Played]) -> Vec<f64> {
    let mut r = vec![START_RATING; entrants];
    for g in games {
        let (a, b) = (g.job.a, g.job.b);
        let expected = 1.0 / (1.0 + 10f64.powf((r[b] - r[a]) / 400.0));
        let score = match g.result {
            GameResult::A => 1.0,
            GameResult::B => 0.0,
            GameResult::Draw => 0.5,
        };
        r[a] += K * (score - expected);
        r[b] -= K * (score - expected);
    }
    r
}

/// The shuffles of the games that the order-free Elo is the mean over.
// nocite: design: own AI (#449): a fixed count, so the same games give the same line, and enough that more shuffles move the mean little
pub const SHUFFLES: u64 = 100;

/// Each entrant's order-free Elo (design: own AI, #449): the mean of its
/// final Elo ([`ratings`]' rule) over [`SHUFFLES`] seeded shuffles of the
/// games. The games are first put in the order of their job (ground, seed,
/// pair, start, side) and result, so the ratings do not depend on the
/// order the games come in; shuffle `n` is a Fisher-Yates shuffle drawn
/// from [`splitmix64`] seeded with `n`.
pub fn order_free_ratings(entrants: usize, games: &[Played]) -> Vec<f64> {
    let score = |r: GameResult| match r {
        GameResult::A => 1.0,
        GameResult::B => 0.0,
        GameResult::Draw => 0.5,
    };
    let rank = |r: GameResult| match r {
        GameResult::A => 0u8,
        GameResult::Draw => 1,
        GameResult::B => 2,
    };
    let mut keyed: Vec<_> = games
        .iter()
        .map(|g| {
            let j = g.job;
            (
                (j.ground, j.seed, j.a, j.b, j.swap_start, j.swap_side),
                rank(g.result),
                score(g.result),
            )
        })
        .collect();
    keyed.sort_by_key(|x| (x.0, x.1));
    let canonical: Vec<(usize, usize, f64)> = keyed
        .iter()
        .map(|&((_, _, a, b, _, _), _, s)| (a, b, s))
        .collect();
    if canonical.len() < 2 {
        return elo_of(entrants, &canonical);
    }
    let mut sum = vec![0.0; entrants];
    for n in 0..SHUFFLES {
        let mut order = canonical.clone();
        let mut state = n;
        for i in (1..order.len()).rev() {
            let j = (splitmix64(&mut state) % (i as u64 + 1)) as usize;
            order.swap(i, j);
        }
        for (s, r) in sum.iter_mut().zip(elo_of(entrants, &order)) {
            *s += r;
        }
    }
    sum.into_iter().map(|s| s / SHUFFLES as f64).collect()
}

/// The final Elo after `games` (house 0's entrant, house 1's, house 0's
/// score), in their order: [`ratings`]' rule.
fn elo_of(entrants: usize, games: &[(usize, usize, f64)]) -> Vec<f64> {
    let mut r = vec![START_RATING; entrants];
    for &(a, b, score) in games {
        // nocite: our own tooling (the usual Elo scale, as in `ratings`)
        let expected = 1.0 / (1.0 + 10f64.powf((r[b] - r[a]) / 400.0));
        r[a] += K * (score - expected);
        r[b] -= K * (score - expected);
    }
    r
}

/// The next number of the splitmix64 generator (our own tooling, #449: a
/// small, fixed generator for the order-free Elo's shuffles).
fn splitmix64(state: &mut u64) -> u64 {
    // nocite: design: own AI (#449): splitmix64's published increment and mixing constants
    *state = state.wrapping_add(0x9E37_79B9_7F4A_7C15);
    let mut z = *state;
    // nocite: design: own AI (#449): splitmix64's published mixing constants and shifts
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    // nocite: design: own AI (#449): splitmix64's published mixing constants and shifts
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    // nocite: design: own AI (#449): splitmix64's published final shift
    z ^ (z >> 31)
}

/// The report of a finished tournament (no timing: the same options give
/// the same text).
pub fn report(o: &Options, grounds: &[Ground], results: &[Result<Played, String>]) -> String {
    let mut s = String::new();
    let games: Vec<Played> = results
        .iter()
        .filter_map(|r| r.as_ref().ok().cloned())
        .collect();
    let _ = writeln!(s, "Glasnost AI tournament (#449)");
    let _ = writeln!(
        s,
        "game {}; grounds {}; seeds {:?}; tick cap {}; games {} ({} failed)",
        o.game,
        grounds
            .iter()
            .map(|g| g.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        o.seeds,
        o.ticks,
        results.len(),
        results.len() - games.len()
    );
    if o.units != 0 {
        let _ = writeln!(s, "Starting units setting for both houses: {}", o.units);
    }
    let _ = writeln!(
        s,
        "Elo: start {START_RATING}, K {K}, games in their listed order; a game at the cap is won at {}/{} of the other's worth, else drawn",
        CAP_WIN.0, CAP_WIN.1
    );
    let rating = ratings(o.entrants.len(), &games);
    // Per entrant: won, drawn, lost; won by the end of the game, by worth.
    let mut tally: BTreeMap<usize, [usize; 5]> = BTreeMap::new();
    for g in &games {
        for (me, mine) in [(g.job.a, GameResult::A), (g.job.b, GameResult::B)] {
            let t = tally.entry(me).or_default();
            match g.result {
                GameResult::Draw => t[1] += 1,
                r if r == mine => {
                    t[0] += 1;
                    t[if g.over { 3 } else { 4 }] += 1;
                }
                _ => t[2] += 1,
            }
        }
    }
    let _ = writeln!(
        s,
        "\n{:<18} {:>7} {:>5} {:>4} {:>5} {:>4}   {:>9} {:>8}",
        "entrant", "rating", "games", "won", "drawn", "lost", "won: end", "by worth"
    );
    let mut order: Vec<usize> = (0..o.entrants.len()).collect();
    order.sort_by(|&x, &y| rating[y].total_cmp(&rating[x]).then(x.cmp(&y)));
    for &i in &order {
        let t = tally.get(&i).copied().unwrap_or_default();
        let _ = writeln!(
            s,
            "{:<18} {:>7.1} {:>5} {:>4} {:>5} {:>4}   {:>9} {:>8}",
            entrant_name(o.entrants[i]),
            rating[i],
            t[0] + t[1] + t[2],
            t[0],
            t[1],
            t[2],
            t[3],
            t[4]
        );
    }
    // design: own AI (#449): the order-free Elo, a second view beside the table's
    let free = order_free_ratings(o.entrants.len(), &games);
    let _ = writeln!(
        s,
        "\norder-free Elo (the mean over {SHUFFLES} seeded shuffles of the game order): {}",
        order
            .iter()
            .map(|&i| format!("{} {:.1}", entrant_name(o.entrants[i]), free[i]))
            .collect::<Vec<_>>()
            .join(", ")
    );
    let strategy = match (o.lua.is_some(), o.mods.is_some()) {
        (true, true) => " lua=FILE --mod MOD",
        (true, false) => " lua=FILE",
        (false, true) => " --mod MOD",
        (false, false) => "",
    };
    let _ = writeln!(
        s,
        "\nreplays: replays/game-NNN.replay for each game below that did not fail; play one again with `{REPLAY_COMMAND} FILE{strategy}` (with GLASNOST_GAME_DIR set for an install ground)"
    );
    let _ = writeln!(
        s,
        "\ngames (house 0 against house 1; start and country index of house 0):"
    );
    for (n, r) in results.iter().enumerate() {
        match r {
            Ok(g) => {
                let res = match g.result {
                    GameResult::A => "house 0",
                    GameResult::B => "house 1",
                    GameResult::Draw => "draw",
                };
                let _ = writeln!(
                    s,
                    "  {n:>3} {} seed {} {} v {} start {} country {}: {res} {} at tick {}, worth {} v {}, hash {}",
                    grounds[g.job.ground].name,
                    g.job.seed,
                    entrant_name(o.entrants[g.job.a]),
                    entrant_name(o.entrants[g.job.b]),
                    u8::from(g.job.swap_start),
                    u8::from(g.job.swap_side),
                    if g.over { "(over)" } else { "(cap)" },
                    g.ticks,
                    g.worth[0],
                    g.worth[1],
                    g.hash
                );
            }
            Err(e) => {
                let _ = writeln!(s, "  {n:>3} failed: {e}");
            }
        }
    }
    s
}

/// The replay file name of game `n`.
fn replay_name(n: usize) -> String {
    format!("game-{n:03}.replay")
}

/// Whether `name` is one of the tournament's own replay names
/// (`game-` and three or more digits, `.replay`), which a run manages.
pub fn is_managed_replay(name: &str) -> bool {
    name.strip_prefix("game-")
        .and_then(|r| r.strip_suffix(".replay"))
        // nocite: our own tooling (`replay_name` writes at least three digits)
        .is_some_and(|d| d.len() >= 3 && d.bytes().all(|b| b.is_ascii_digit()))
}

/// Runs the tournament on `grounds`; writes the report and the replays to
/// `o.out` and returns the report.
///
/// The output folder may be reused (#470): the old report is removed
/// first, then every managed replay ([`is_managed_replay`]) that is not
/// a successful game of this run, so afterwards the managed replays are
/// exactly this report's successful games. Other files in the folder are
/// left alone.
pub fn run_on(o: &Options, grounds: &[Ground]) -> Result<String, String> {
    // The headless tournament resolves the packages without going through
    // the client's Apply step. Validate every map before writing any output.
    let subscribed = o
        .mods
        .as_ref()
        .is_some_and(|m| m.scripts().iter().any(|s| s.subscribes_mod_action()));
    for g in grounds {
        g.rules.validate_mod_actions()?;
        glasnost_ai::game::check_action_listener(g.rules.mod_action_definitions(), subscribed)
            .map_err(|why| why.to_string())?;
    }
    let jobs = jobs(o, grounds.len());
    let results = play_all(o, grounds, &jobs);
    let text = report(o, grounds, &results);
    let out = std::path::Path::new(&o.out);
    let replays = out.join("replays");
    std::fs::create_dir_all(&replays).map_err(|e| e.to_string())?;
    let report_file = out.join("report.txt");
    if let Err(e) = std::fs::remove_file(&report_file)
        && e.kind() != std::io::ErrorKind::NotFound
    {
        return Err(e.to_string());
    }
    let current: std::collections::BTreeSet<String> = results
        .iter()
        .enumerate()
        .filter(|(_, r)| r.is_ok())
        .map(|(n, _)| replay_name(n))
        .collect();
    let mut stale = Vec::new();
    for entry in std::fs::read_dir(&replays).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().to_string_lossy().into_owned();
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        if (kind.is_file() || kind.is_symlink())
            && is_managed_replay(&name)
            && !current.contains(&name)
        {
            stale.push(entry.path());
        }
    }
    stale.sort();
    for path in stale {
        std::fs::remove_file(&path).map_err(|e| e.to_string())?;
    }
    for (n, r) in results.iter().enumerate() {
        if let Ok(g) = r {
            std::fs::write(replays.join(replay_name(n)), &g.replay).map_err(|e| e.to_string())?;
        }
    }
    std::fs::write(report_file, &text).map_err(|e| e.to_string())?;
    let has_scripts = o.entrants.iter().any(|e| scripts::is_lua_script(e.script))
        || o.mods.as_deref().is_some_and(|m| !m.scripts().is_empty());
    if has_scripts && let Some(e) = results.iter().find_map(|r| r.as_ref().err()) {
        return Err(e.clone());
    }
    Ok(text)
}

/// Runs the tournament: on the fixture's grounds, or on the install at
/// `dir` (`game=install`).
pub fn run(o: &Options, dir: Option<&str>) -> Result<String, String> {
    let grounds = match o.game.as_str() {
        "fixture" => {
            if o.mods.as_deref().is_some_and(|m| !m.rules().is_empty()) {
                return Err("mod rules require game=install and GLASNOST_GAME_DIR".into());
            }
            if !o.mod_maps.is_empty() {
                return Err("mod map selection requires game=install and GLASNOST_GAME_DIR".into());
            }
            let all = fixture_grounds();
            let mut picked = Vec::new();
            let mut all: Vec<Option<Ground>> = all.into_iter().map(Some).collect();
            for &m in &o.maps {
                let g = all
                    .get_mut(m)
                    .and_then(Option::take)
                    .ok_or_else(|| format!("no fixture ground {m} (or twice)"))?;
                picked.push(g);
            }
            picked
        }
        "install" => {
            let dir = dir.ok_or("game=install needs GLASNOST_GAME_DIR")?;
            install_grounds_with_mods(
                std::path::Path::new(dir),
                &o.maps,
                &o.mod_maps,
                o.sides,
                o.mods.as_deref(),
            )?
        }
        g => return Err(format!("unknown game {g}")),
    };
    run_on(o, &grounds)
}

/// The install's grounds: its maps of the given listing indices and any named
/// mod maps, with the first open country of each of the two sides and optional
/// mod rules applied.
fn install_grounds_with_mods(
    dir: &std::path::Path,
    maps: &[usize],
    mod_maps: &[String],
    sides: Option<(i32, i32)>,
    mods: Option<&ModSet>,
) -> Result<Vec<Ground>, String> {
    pollster::block_on(async {
        let mut vfs = crate::local_lane::mount(dir)
            .await
            .map_err(|e| format!("could not read the install ({:?})", e.kind()))?;
        let layers = glasnost_rules::layers::Layers::from_flag(
            std::env::var("GLASNOST_PLAY_FIXES").ok().as_deref(),
        );
        if let Some(mods) = mods {
            // Check target_game against the unmodified base install countries,
            // matching Client::reset_generator so a rules patch cannot spoof it.
            let base = glasnost_convert::import(
                &mut vfs,
                &glasnost_convert::ImportOptions {
                    diagnostics: false,
                    ..Default::default()
                },
            )
            .await;
            let base_resolved = glasnost_app::game::RuleFiles::default()
                .resolve_menu(
                    (base.tree, base.provenance),
                    glasnost_rules::layers::Layers::REFERENCE,
                    glasnost_rules::ResolveOptions {
                        render_rules_hash: false,
                    },
                )
                .map_err(|e| format!("the base rules did not resolve: {e}"))?;
            let base_sim = SimRules::new(&base_resolved.ruleset, &base_resolved.sim_rules_hash);
            let countries =
                glasnost_app::game::install::offered_countries(&base_resolved.ruleset, &base_sim);
            let pack = glasnost_mapgen::Pack::from_countries(&countries);
            mods.check_target(pack)?;
        }
        let default_rules = glasnost_app::game::RuleFiles::default();
        let rule_files = mods.map_or(&default_rules, ModSet::rules);
        let listings = glasnost_convert::find::find_maps(&vfs).await;
        let mut out = Vec::new();
        let mut push_ground = |name: String, inputs: glasnost_convert::game::GameInputs| {
            let (Ok(resolved), Some(tiles)) = (inputs.resolved, inputs.tiles) else {
                return Err(format!("{name} did not load"));
            };
            let rules = Arc::new(SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash));
            let by_side = crate::skirmish_lane::side_countries(&rules);
            let (a, b) = match sides {
                Some(p) => p,
                None => {
                    let mut k = by_side.keys();
                    match (k.next(), k.next()) {
                        (Some(&a), Some(&b)) => (a, b),
                        _ => return Err("fewer than two sides".into()),
                    }
                }
            };
            let country = |s: i32| {
                by_side
                    .get(&s)
                    .cloned()
                    .ok_or_else(|| format!("no open country of side {s}"))
            };
            out.push(Ground {
                name,
                rules: rules.clone(),
                map: inputs.map,
                tiles: Arc::new(tiles),
                countries: [country(a)?, country(b)?],
            });
            Ok(())
        };
        for &m in maps {
            let listing = listings.get(m).ok_or_else(|| format!("no map {m}"))?;
            let bytes = vfs
                .read(&listing.file)
                .await
                .map_err(|_| format!("map {m} unreadable"))?;
            let loaded = glasnost_convert::game::load_with_rules(
                &mut vfs,
                bytes,
                "install".into(),
                layers,
                glasnost_convert::game::LoadOptions::default(),
                rule_files,
            )
            .await;
            push_ground(format!("install map {m}"), loaded.inputs)?;
        }
        if !mod_maps.is_empty() {
            let available = mods.map(ModSet::maps).unwrap_or_default();
            for query in mod_maps {
                let found = available
                    .iter()
                    .find(|m| {
                        m.name().eq_ignore_ascii_case(query)
                            || m.name()
                                .strip_prefix("Mod ")
                                .is_some_and(|n| n.eq_ignore_ascii_case(query))
                    })
                    .ok_or_else(|| format!("no mod map matching {query:?}"))?;
                let loaded = glasnost_convert::game::load_with_rules(
                    &mut vfs,
                    found.bytes().to_vec(),
                    found.name().to_owned(),
                    layers,
                    glasnost_convert::game::LoadOptions::default(),
                    rule_files,
                )
                .await;
                push_ground(found.name().to_owned(), loaded.inputs)?;
            }
        }
        Ok(out)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_mod(
        tag: &str,
        manifest: &str,
        extra: &[(&str, &str)],
    ) -> (std::path::PathBuf, Arc<ModSet>) {
        let dir =
            std::env::temp_dir().join(format!("glasnost-ai-tourney-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mod.json"), manifest).unwrap();
        for (name, body) in extra {
            std::fs::write(dir.join(name), body).unwrap();
        }
        let mods = load_mod_set(&[ModInput::Dir(dir.clone())]).unwrap();
        (dir, mods)
    }

    #[test]
    fn mod_action_listener_checked_for_all_grounds_before_output() {
        let (dir, scripts) = temp_mod(
            "action",
            r#"{"schema":1,"name":"Radio","scripts":[{"file":"radio.lua","events":["mod_action"]}]}"#,
            &[("radio.lua", "memory.calls = (memory.calls or 0) + 1")],
        );
        let mut grounds = fixture_grounds();
        let mut r = fixture::ruleset();
        let defs = glasnost_rules::jsonc::parse(r#"{
            "actions":[{"id":"radio","label":"Radio","kind":"ability","target":"none","effect":"custom"}]
        }"#).unwrap();
        r.sim.general.mod_actions = Some(glasnost_rules::de::from_node(&defs).unwrap());
        grounds[1].rules = Arc::new(SimRules::new(&r, "radio"));
        let out = dir.join("results");
        let mut options = Options {
            out: out.to_str().unwrap().into(),
            ticks: 2,
            threads: 1,
            ..Default::default()
        };
        options.entrants.truncate(2);
        assert!(
            run_on(&options, &grounds)
                .unwrap_err()
                .contains("mod_action")
        );
        assert!(!out.exists());
        options.mods = Some(scripts);
        run_on(&options, &grounds).unwrap();
        assert!(out.join("report.txt").is_file());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn tournament_uses_defaults_once_and_ai_replay_requires_compatible_options() {
        use glasnost_sim::save::Replay;
        let manifest = r#"{"schema":1,"name":"Waves","options":[
            {"key":"enabled","type":"bool","label":"Enabled","default":true}
        ],"scripts":[{"file":"check.lua","events":["start"]}]}"#;
        let script = [(
            "check.lua",
            "if game.options.enabled ~= true then missing() end",
        )];
        let (dir, mods) = temp_mod("options", manifest, &script);
        let options = Options {
            mods: Some(mods.clone()),
            ticks: 8,
            ..Default::default()
        };
        let played = play(&options, &fixture_grounds()[0], jobs(&options, 1)[0]).unwrap();
        let replay = Replay::from_bytes(&played.replay).unwrap();
        assert_eq!(replay.mod_options, mods.option_defaults());
        assert!(
            crate::headless::replay(&replay)
                .unwrap_err()
                .contains("--mod")
        );
        assert!(
            replay_with_mods(&played.replay, None, None, None)
                .unwrap_err()
                .contains("--mod")
        );
        let (new_dir, changed) = temp_mod(
            "changed-default",
            &manifest.replace("true", "false"),
            &script,
        );
        assert_ne!(changed.option_defaults(), replay.mod_options);
        let report = replay_with_mods(&played.replay, None, None, Some(&changed)).unwrap();
        assert!(report.contains(&played.hash));
        let (bad_dir, bad) = temp_mod(
            "changed-key",
            &manifest.replace("enabled", "active"),
            &script,
        );
        let error = replay_with_mods(&played.replay, None, None, Some(&bad)).unwrap_err();
        assert!(error.contains("mod options"), "{error}");
        for d in [dir, new_dir, bad_dir] {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    #[test]
    fn fixture_rejects_mod_rules() {
        let (dir, mods) = temp_mod(
            "rules",
            r#"{"schema":1,"name":"RulesMod","rules":["patch.jsonc"]}"#,
            &[("patch.jsonc", r#"{"schema":1,"mode":"patch"}"#)],
        );
        let o = Options {
            mods: Some(mods),
            ..Default::default()
        };
        let err = run(&o, None).unwrap_err();
        assert_eq!(err, "mod rules require game=install and GLASNOST_GAME_DIR");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn target_game_is_enforced_by_check_target() {
        let (free_dir, free_mod) = temp_mod(
            "free",
            r#"{"schema":1,"name":"FreeOnly","target_game":"free","ai":"bot.lua"}"#,
            &[("bot.lua", "memory.x = 1")],
        );
        let (yr_dir, yr_mod) = temp_mod(
            "yr",
            r#"{"schema":1,"name":"YrOnly","target_game":"yr","ai":"bot.lua"}"#,
            &[("bot.lua", "memory.x = 1")],
        );
        let free_pack = glasnost_mapgen::Pack::from_countries(&[
            "Averne".into(),
            "Dravik".into(),
            "Lithe".into(),
        ]);
        let yr_pack = glasnost_mapgen::Pack::from_countries(&["America".into(), "Russia".into()]);

        assert!(free_mod.check_target(free_pack).is_ok());
        assert!(
            free_mod
                .check_target(yr_pack)
                .unwrap_err()
                .contains("FreeOnly targets Free Pack, not Yuri's Revenge.")
        );
        assert!(yr_mod.check_target(yr_pack).is_ok());
        assert!(
            yr_mod
                .check_target(free_pack)
                .unwrap_err()
                .contains("YrOnly targets Yuri's Revenge, not Free Pack.")
        );
        let _ = std::fs::remove_dir_all(&free_dir);
        let _ = std::fs::remove_dir_all(&yr_dir);
    }

    #[test]
    fn replay_ground_prefers_fixture_over_mod_prefix_fallback() {
        use glasnost_convert::map::synth::{MapText, Record, record_bytes};
        use glasnost_map::Footprint;

        let cells = Footprint::new(12, 12, [0, 0, 12, 12]).visiting_order(false);
        let records: Vec<_> = cells
            .iter()
            .map(|p| Record {
                x: p.x as u16,
                y: p.y as u16,
                tile: 0,
                sub_tile: 0,
                level: 0,
                ice: 0,
            })
            .collect();
        let map_text = MapText {
            ini: "[Basic]\nNewINIFormat=4\n[Map]\nSize=0,0,12,12\nLocalSize=0,0,12,12\nTheater=TEMPERATE\n[Waypoints]\n0=9010\n1=14015\n\
                [Header]\nNumberStartingPoints=2\nStartX=0\nStartY=0\nWidth=24\nHeight=24\nWaypoint1=13,7\nWaypoint2=13,17\n\
                [Preview]\nSize=0,0,2,2\n"
                .into(),
            terrain: Some(record_bytes(&records)),
            preview: Some(vec![111; 12]),
            ..Default::default()
        }
        .text();

        let dir =
            std::env::temp_dir().join(format!("glasnost-ai-tourney-map-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("mod.json"),
            r#"{"schema":1,"name":"MapShadow","maps":[{"name":"Synthetic","file":"s.map"}]}"#,
        )
        .unwrap();
        std::fs::write(dir.join("s.map"), map_text.as_bytes()).unwrap();
        let mods = load_mod_set(&[ModInput::Dir(dir.clone())]).unwrap();

        // Fixture replay "synthetic" must resolve to the fixture ground without GLASNOST_GAME_DIR.
        let g = replay_ground_with_mods("synthetic", None, Some(&mods)).unwrap();
        assert_eq!(g.name, "synthetic");

        // Exact "Mod Synthetic" or content hash still selects the mod map (and asks for GLASNOST_GAME_DIR).
        let mod_map = &mods.maps()[0];
        let err_exact = replay_ground_with_mods(mod_map.name(), None, Some(&mods))
            .err()
            .unwrap();
        assert!(err_exact.contains("GLASNOST_GAME_DIR"), "{err_exact}");
        let err_hash = replay_ground_with_mods(mod_map.hash(), None, Some(&mods))
            .err()
            .unwrap();
        assert!(err_hash.contains("GLASNOST_GAME_DIR"), "{err_hash}");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn parse_entrant_checks_named_ais_before_case_insensitive_mod_prefix() {
        let (dir, mods) = temp_mod(
            "entrant",
            r#"{"schema":1,"name":"EntrantMod","ais":[{"name":"mod2","file":"a.lua"},{"name":"Other","file":"b.lua"}]}"#,
            &[("a.lua", "memory.a = 1"), ("b.lua", "memory.b = 1")],
        );
        // Exact case-insensitive named AI "mod2" takes precedence over positional slot mod2 (#1).
        let named = parse_entrant_with_mods("MOD2:hard", Some(&mods)).unwrap();
        assert_eq!(named.script, scripts::MOD_ID_BASE);
        assert_eq!(named.difficulty, AiDifficulty::Hard);

        // Positional fallback accepts any casing of "mod<1..=16>".
        let slot1 = parse_entrant_with_mods("Mod1:easy", Some(&mods)).unwrap();
        assert_eq!(slot1.script, scripts::MOD_ID_BASE);
        let slot3 = parse_entrant_with_mods("mOd3:normal", Some(&mods)).unwrap();
        assert_eq!(slot3.script, scripts::MOD_ID_BASE + 2);
        // Non-ASCII prefix must not panic.
        assert!(parse_entrant_with_mods("é1:normal", Some(&mods)).is_err());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
