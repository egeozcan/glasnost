//! The Deathmatch tournament: our own tooling, no game behaviour, so no
//! spec applies and the numbers are ours.
//!
//! Each game is a free-for-all Deathmatch (docs/game/deathmatch.md) of
//! `seats` players on one ground, every seat played by one of the entrants
//! (`glasnost_ai::deathmatch::Strategy`, by name: `baseline`, `plan` or a
//! tuned `plan:…`). The tool thinks for each house itself and issues its
//! orders as a person's, so different plans share a game and the replay
//! holds every order. Over the rotations `r` of a seed, seat `i` plays
//! entrant `(i + r) % entrants` and country `(i + r + seed) % countries`
//! (indices into the options' list), so the entrants share the starts and,
//! over the seeds, the countries.
//!
//! **Scoring.** A win is 1 point, shared on a draw among the houses still
//! in at the last elimination. A house's placement is the number of houses
//! eliminated strictly before it over `seats - 1`: 1 for a winner, 0 for
//! the first out.
//!
//! The report holds counts only (no type, country or map names, no rules
//! values), on stdout and in `out/report.txt`. `game=fixture` plays the
//! synthetic skirmish (CI-safe); `game=install` reads the install named by
//! `GLASNOST_GAME_DIR` and is local only.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use glasnost_ai::deathmatch::{self as dmai, Strategy};
use glasnost_ai::fixture;
use glasnost_ai::game::Game;
use glasnost_ai::skirmish;
use glasnost_map::Map;
use glasnost_map::terrain::TileCatalogue;
use glasnost_sim::deathmatch as dm;
use glasnost_sim::econ::setup::{self, Player, Settings};
use glasnost_sim::econ::{TypeRef, production};
use glasnost_sim::rules::SimRules;
use glasnost_sim::world::{HouseId, World};

/// The usage line.
pub const USAGE: &str = "dm-tournament [game=fixture|install] [maps=0,3-5] [seats=2] [entrants=baseline,plan] [countries=0,1] [seeds=0-2] [rotations=all|N] [threads=4] [out=DIR] [verbose] | dm-tournament list";

/// The run's options (`key=value` words).
#[derive(Clone, Debug)]
pub struct Options {
    /// `fixture` or `install`.
    pub game: String,
    /// Map listing indices (the fixture has one map, 0).
    pub maps: Vec<usize>,
    /// Players per game.
    pub seats: usize,
    /// The entrants.
    pub entrants: Vec<Strategy>,
    /// Indices into the ground's open countries.
    pub countries: Vec<usize>,
    /// Seeds.
    pub seeds: Vec<u32>,
    /// Rotations per seed (at most `seats`).
    pub rotations: usize,
    /// Worker threads.
    pub threads: usize,
    /// Output folder.
    pub out: String,
    /// Print each game's line to stderr as it ends.
    pub verbose: bool,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            game: "fixture".into(),
            maps: vec![0],
            seats: 2,
            entrants: vec![Strategy::Baseline, dmai::DEFAULT],
            countries: vec![0, 1],
            seeds: vec![0],
            rotations: usize::MAX,
            threads: 4,
            out: "local-lane/dm-tournament".into(),
            verbose: false,
        }
    }
}

/// A list of numbers and inclusive ranges: `0,3-5`.
fn numbers(v: &str) -> Result<Vec<usize>, String> {
    let mut out = Vec::new();
    for x in v.split(',') {
        let n = |s: &str| s.trim().parse().map_err(|_| format!("bad number {x}"));
        match x.split_once('-') {
            Some((a, b)) => out.extend(n(a)?..=n(b)?),
            None => out.push(n(x)?),
        }
    }
    Ok(out)
}

impl Options {
    /// Parses `key=value` words.
    pub fn parse(args: &[String]) -> Result<Self, String> {
        let mut o = Self::default();
        for a in args {
            if a == "verbose" {
                o.verbose = true;
                continue;
            }
            let Some((k, v)) = a.split_once('=') else {
                return Err(format!("not key=value: {a}"));
            };
            let bad = |_| format!("bad value for {k}: {v}");
            match k {
                "game" => o.game = v.into(),
                "maps" => o.maps = numbers(v)?,
                "seats" => o.seats = v.parse().map_err(bad)?,
                "entrants" => {
                    o.entrants = v
                        .split(',')
                        .map(|s| Strategy::parse(s).ok_or_else(|| format!("unknown plan {s}")))
                        .collect::<Result<_, _>>()?;
                }
                "countries" => o.countries = numbers(v)?,
                "seeds" => o.seeds = numbers(v)?.into_iter().map(|s| s as u32).collect(),
                "rotations" if v == "all" => o.rotations = usize::MAX,
                "rotations" => o.rotations = v.parse().map_err(bad)?,
                "threads" => o.threads = v.parse().map_err(bad)?,
                "out" => o.out = v.into(),
                _ => return Err(format!("unknown option {k}")),
            }
        }
        if o.entrants.is_empty() || o.countries.is_empty() || o.seats < 2 {
            return Err("need an entrant, a country and two seats".into());
        }
        if o.maps.is_empty() || o.seeds.is_empty() {
            return Err("no map or no seed".into());
        }
        o.rotations = o.rotations.clamp(1, o.seats);
        Ok(o)
    }
}

/// One ground.
pub struct Ground {
    /// The map's listing index.
    pub index: usize,
    /// The rules.
    pub rules: Arc<SimRules>,
    /// The map.
    pub map: Map,
    /// Its tiles.
    pub tiles: Arc<TileCatalogue>,
    /// The open countries.
    pub countries: Vec<String>,
}

/// The fixture's ground: the synthetic skirmish map with two more starts,
/// north and south, for games of up to four (test data of our own).
pub fn fixture_ground() -> Ground {
    let rules = fixture::rules();
    let mut map = fixture::map();
    for (k, dy) in [(2u16, -fixture::START_DX), (3, fixture::START_DX)] {
        let c = fixture::at(0, dy);
        map.waypoints.insert(k, (c.x as i16, c.y as i16));
    }
    let countries = crate::skirmish_lane::countries(&rules)
        .into_iter()
        .map(|(_, n)| n)
        .collect();
    Ground {
        index: 0,
        rules,
        map,
        tiles: fixture::catalogue(),
        countries,
    }
}

/// One game.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Job {
    /// Index into the grounds.
    pub ground: usize,
    /// The seed.
    pub seed: u32,
    /// The rotation.
    pub rot: usize,
}

/// One house's record.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Seat {
    /// Entrant index.
    pub entrant: usize,
    /// Country index, into the options' list.
    pub country: usize,
    /// The fielded army at the bell.
    pub bell: dm::Army,
    /// The cost of that army.
    pub bell_worth: i64,
    /// The tick the house was eliminated, if it was.
    pub out: Option<i32>,
    /// Points: 1 for a win, shared on a draw.
    pub win: f64,
    /// Placement, 0 to 1.
    pub place: f64,
}

/// One game's record.
#[derive(Clone, Debug)]
pub struct Played {
    /// The game.
    pub job: Job,
    /// The houses, in seat order.
    pub seats: Vec<Seat>,
    /// The tick the game ended at.
    pub ticks: i32,
    /// The state hash at the end, its first 16 digits.
    pub hash: String,
    /// The replay's bytes: the setup and every house's orders.
    pub replay: Vec<u8>,
}

fn army_worth(w: &World, h: HouseId) -> i64 {
    w.objects
        .values()
        .filter(|o| o.owner == Some(h) && dm::fighter(w, o))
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

fn defeated(w: &World, h: HouseId) -> bool {
    let x = &w.houses[usize::from(h.0)];
    x.removed || x.econ.result.defeated
}

/// Plays one game.
pub fn play(o: &Options, g: &Ground, job: Job) -> Result<Played, String> {
    let n = o.seats;
    if skirmish::start_cells(&g.map).len() < n {
        return Err(format!("map {} has fewer than {n} starts", g.index));
    }
    let mut seats: Vec<Seat> = (0..n)
        .map(|i| Seat {
            entrant: (i + job.rot) % o.entrants.len(),
            country: (i + job.rot + job.seed as usize) % o.countries.len(),
            ..Default::default()
        })
        .collect();
    let players = seats
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let c = o.countries[s.country];
            Ok(Player {
                name: format!("P{i}"),
                country: g
                    .countries
                    .get(c)
                    .cloned()
                    .ok_or_else(|| format!("no country {c}"))?,
                start: Some(i as u32),
                ai: false,
                values: Default::default(),
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let mut s = setup::skirmish(&g.rules, &players, Settings::default(), 0, job.seed);
    dm::configure(&mut s);
    let mut game = Game::new(g.rules.clone(), &g.map, "dm", g.tiles.clone(), s)
        .map_err(|e| format!("{e:?}"))?;
    // nocite: our own tooling (past the overtime pulse that removes any fighter left)
    let cap = dm::OVERTIME + dm::PULSE * 25;
    while game.outcome().is_none() && game.world.tick < cap {
        if game.world.tick == dm::BELL - 1 {
            let armies = dm::armies(&game.world);
            for (i, s) in seats.iter_mut().enumerate() {
                s.bell = armies[i];
                s.bell_worth = army_worth(&game.world, HouseId(i as u8));
            }
        }
        for (i, s) in seats.iter().enumerate() {
            let h = HouseId(i as u8);
            if defeated(&game.world, h) {
                continue;
            }
            for order in dmai::think_as(&game.world, h, job.seed, o.entrants[s.entrant]) {
                game.issue(h, order);
            }
        }
        game.step();
        game.world.effects.clear();
        for (i, s) in seats.iter_mut().enumerate() {
            if s.out.is_none() && defeated(&game.world, HouseId(i as u8)) {
                s.out = Some(game.world.tick);
            }
        }
    }
    let last = seats.iter().filter_map(|s| s.out).max();
    let alive: Vec<usize> = (0..n).filter(|&i| seats[i].out.is_none()).collect();
    let winners: Vec<usize> = if alive.is_empty() {
        (0..n).filter(|&i| seats[i].out == last).collect()
    } else {
        alive
    };
    let outs: Vec<Option<i32>> = seats.iter().map(|s| s.out).collect();
    for (i, s) in seats.iter_mut().enumerate() {
        if winners.contains(&i) {
            s.win = 1.0 / winners.len() as f64;
        }
        let before = outs
            .iter()
            .filter(|t| match (**t, s.out) {
                (Some(t), Some(me)) => t < me,
                (Some(_), None) => true,
                (None, _) => false,
            })
            .count();
        s.place = before as f64 / (n - 1) as f64;
    }
    Ok(Played {
        job,
        seats,
        ticks: game.world.tick,
        hash: game.state_hash()[..16].to_owned(),
        replay: game.replay().to_bytes(),
    })
}

/// Every game of the options on `grounds` grounds, in order: ground,
/// seed, rotation.
pub fn jobs(o: &Options, grounds: usize) -> Vec<Job> {
    let mut out = Vec::new();
    for ground in 0..grounds {
        for &seed in &o.seeds {
            for rot in 0..o.rotations {
                out.push(Job { ground, seed, rot });
            }
        }
    }
    out
}

/// Plays all jobs on worker threads; the results in job order.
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
                    if o.verbose
                        && let Ok(p) = &r
                    {
                        eprintln!("{}", game_line(o, grounds, p));
                    }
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

fn game_line(o: &Options, grounds: &[Ground], p: &Played) -> String {
    let mut s = format!(
        "map {} seed {} rot {}: end {} hash {}:",
        grounds[p.job.ground].index, p.job.seed, p.job.rot, p.ticks, p.hash
    );
    for (i, x) in p.seats.iter().enumerate() {
        let end = match x.out {
            None => "won".to_string(),
            Some(t) if x.win > 0.0 => format!("drew {t}"),
            Some(t) => format!("out {t}"),
        };
        let _ = write!(
            s,
            " [{i} {} c{} bell {}i+{}v ${} {end}]",
            o.entrants[x.entrant].name(),
            o.countries[x.country],
            x.bell.infantry,
            x.bell.vehicles,
            x.bell_worth,
        );
    }
    s
}

/// Per plan: seats played, points won, placement, worth and units at the
/// bell, summed.
#[derive(Clone, Copy, Debug, Default)]
struct Tally {
    seats: usize,
    wins: f64,
    place: f64,
    worth: i64,
    units: usize,
}

impl Tally {
    fn add(&mut self, x: &Seat) {
        self.seats += 1;
        self.wins += x.win;
        self.place += x.place;
        self.worth += x.bell_worth;
        self.units += x.bell.total();
    }
}

/// The report of a finished tournament (no timing: the same options give
/// the same text).
pub fn report(o: &Options, grounds: &[Ground], results: &[Result<Played, String>]) -> String {
    let mut s = String::new();
    let games: Vec<&Played> = results.iter().filter_map(|r| r.as_ref().ok()).collect();
    let _ = writeln!(
        s,
        "Deathmatch tournament: game {}, maps {:?}, seats {}, countries {:?}, seeds {:?}, rotations {}, games {} ({} failed)",
        o.game,
        grounds.iter().map(|g| g.index).collect::<Vec<_>>(),
        o.seats,
        o.countries,
        o.seeds,
        o.rotations,
        results.len(),
        results.len() - games.len()
    );
    // Plans listed twice are the same plan: tally by name.
    let mut by: BTreeMap<String, Tally> = BTreeMap::new();
    let mut by_country: BTreeMap<(String, usize), Tally> = BTreeMap::new();
    for g in &games {
        for x in &g.seats {
            let name = o.entrants[x.entrant].name();
            by.entry(name.clone()).or_default().add(x);
            by_country
                .entry((name, o.countries[x.country]))
                .or_default()
                .add(x);
        }
    }
    let total: f64 = by.values().map(|t| t.wins).sum();
    let _ = writeln!(
        s,
        "\n{:<36} {:>6} {:>8} {:>7} {:>7} {:>9} {:>8} {:>6}",
        "plan", "seats", "wins", "share", "win%", "placement", "bell $", "units"
    );
    for (name, t) in &by {
        let k = t.seats.max(1) as f64;
        let _ = writeln!(
            s,
            "{name:<36} {:>6} {:>8.2} {:>6.1}% {:>6.1}% {:>9.3} {:>8.0} {:>6.1}",
            t.seats,
            t.wins,
            100.0 * t.wins / total.max(1.0),
            100.0 * t.wins / k,
            t.place / k,
            t.worth as f64 / k,
            t.units as f64 / k
        );
    }
    let _ = writeln!(s, "\nby country (plan, country: seats, win%, placement):");
    for ((name, c), t) in &by_country {
        let k = t.seats.max(1) as f64;
        let _ = writeln!(
            s,
            "  {name:<36} c{c:<3} {:>4} {:>6.1}% {:>6.3}",
            t.seats,
            100.0 * t.wins / k,
            t.place / k
        );
    }
    let _ = writeln!(s, "\ngames:");
    for r in results {
        match r {
            Ok(p) => {
                let _ = writeln!(s, "  {}", game_line(o, grounds, p));
            }
            Err(e) => {
                let _ = writeln!(s, "  failed: {e}");
            }
        }
    }
    s
}

/// Mounts the install and loads the grounds.
fn install_grounds(dir: &std::path::Path, maps: &[usize]) -> Result<Vec<Ground>, String> {
    pollster::block_on(async {
        let mut vfs = crate::local_lane::mount(dir)
            .await
            .map_err(|e| format!("could not read the install ({:?})", e.kind()))?;
        let layers = glasnost_rules::layers::Layers::from_flag(
            std::env::var("GLASNOST_PLAY_FIXES").ok().as_deref(),
        );
        let listings = glasnost_convert::find::find_maps(&vfs).await;
        let mut out = Vec::new();
        for &m in maps {
            let listing = listings.get(m).ok_or_else(|| format!("no map {m}"))?;
            let bytes = vfs
                .read(&listing.file)
                .await
                .map_err(|_| format!("map {m} unreadable"))?;
            let inputs =
                glasnost_convert::game::load(&mut vfs, bytes, "install".into(), layers).await;
            let (Ok(resolved), Some(tiles)) = (inputs.resolved, inputs.tiles) else {
                return Err(format!("map {m} did not load"));
            };
            let rules = Arc::new(SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash));
            let countries = crate::skirmish_lane::countries(&rules)
                .into_iter()
                .map(|(_, n)| n)
                .collect();
            out.push(Ground {
                index: m,
                rules,
                map: inputs.map,
                tiles: Arc::new(tiles),
                countries,
            });
        }
        Ok(out)
    })
}

/// The install's maps by listing index, with their start counts and how
/// many starts stand on a usable cell, then the open countries by index
/// with their sides (counts only).
pub fn list(dir: &std::path::Path) -> Result<String, String> {
    pollster::block_on(async {
        let mut vfs = crate::local_lane::mount(dir)
            .await
            .map_err(|e| format!("could not read the install ({:?})", e.kind()))?;
        let listings = glasnost_convert::find::find_maps(&vfs).await;
        let mut s = String::new();
        let mut sides = None;
        for (i, l) in listings.iter().enumerate() {
            let Ok(bytes) = vfs.read(&l.file).await else {
                continue;
            };
            let inputs = glasnost_convert::game::load(
                &mut vfs,
                bytes,
                "install".into(),
                glasnost_rules::layers::Layers::from_flag(None),
            )
            .await;
            let (Ok(resolved), Some(tiles)) = (&inputs.resolved, inputs.tiles) else {
                continue;
            };
            let rules = Arc::new(SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash));
            if sides.is_none() {
                sides = Some(
                    crate::skirmish_lane::countries(&rules)
                        .into_iter()
                        .map(|(k, _)| {
                            rules
                                .econ
                                .tech
                                .country_side
                                .get(k as usize)
                                .copied()
                                .flatten()
                        })
                        .collect::<Vec<_>>(),
                );
            }
            let starts = skirmish::start_cells(&inputs.map);
            let usable = glasnost_sim::load::new_game(
                rules.clone(),
                &inputs.map,
                Arc::new(tiles),
                &setup::skirmish(&rules, &[], Settings::default(), 0, 0),
            )
            .map(|w| starts.iter().filter(|&&c| w.cells.usable(c)).count())
            .unwrap_or(0);
            let _ = writeln!(
                s,
                "map {i}: starts {} usable {usable} multiplayer {}",
                starts.len(),
                l.multiplayer
            );
        }
        for (k, side) in sides.unwrap_or_default().into_iter().enumerate() {
            let _ = writeln!(s, "country {k}: side {side:?}");
        }
        Ok(s)
    })
}

/// Runs the tournament: on the fixture's ground, or on the install at
/// `dir` (`game=install`); writes the report to `o.out` and returns it.
pub fn run(o: &Options, dir: Option<&std::path::Path>) -> Result<String, String> {
    let grounds = match o.game.as_str() {
        "fixture" => {
            if o.maps != [0] {
                return Err("the fixture has one map, 0".into());
            }
            vec![fixture_ground()]
        }
        "install" => install_grounds(dir.ok_or("game=install needs GLASNOST_GAME_DIR")?, &o.maps)?,
        g => return Err(format!("unknown game {g}")),
    };
    let js = jobs(o, grounds.len());
    let results = play_all(o, &grounds, &js);
    let text = report(o, &grounds, &results);
    let out = std::path::Path::new(&o.out);
    std::fs::create_dir_all(out).map_err(|e| e.to_string())?;
    std::fs::write(out.join("report.txt"), &text).map_err(|e| e.to_string())?;
    Ok(text)
}
