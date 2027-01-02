//! The skirmish setup screen: its model, its mapping to a [`GameSetup`]
//! (S-0412) and its layout.
//!
//! Which values the screen offers and their ranges are interface matters
//! (S-0412 claim 1); the defaults and slider ranges come from the rules
//! ([`SetupRules`], S-0412 Import mapping and Constants).
//!
//! The network lobby (`glasnost_net::lobby`, M9) holds the same [`Setup`]
//! for a room, so the model serializes; there a [`SlotKind::Human`] row is a
//! person's row, taken by one member of the room or open.

pub mod options;
pub mod resume;

use glasnost_ai::scripts::{self, REGISTRY};
use glasnost_rules::layers::{Layers, PLAY_FIXES_NAME};
use glasnost_sim::econ::setup::{self, HouseValues, LobbyChoice, Player, Settings};
use glasnost_sim::mod_options::{Constraint, ModOptions, Value};
use glasnost_sim::rules::SimRules;
use glasnost_sim::world::{AiDifficulty, AiSeat, GameSetup};
use serde::{Deserialize, Serialize};

use crate::draw::{DrawList, Rgba, colour};
use crate::font;
use crate::geom::{self, Point, Rect, SafeArea};
use crate::mappick::{self, FilterKind, Shown};
use crate::widget::{self, ScrollMetrics, Targets};

/// The most player rows the screen shows: one human row and up to seven
/// computer rows (S-0412 claim 15).
pub const MAX_SLOTS: usize = 8; // spec: S-0412 claim 15 (at most eight rows)
/// Team numbers offered besides no team (S-0412 claim 15 and Terms).
pub const TEAMS: u8 = 4; // spec: S-0412 claim 15 (no team and four distinct teams)

/// The paced period of game-speed index `speed` in milliseconds: 16 × s for
/// s from 1 to 6, 8 at index 0 (S-0201 claims 4 and 5). The client paces
/// a single-player game's ticks by it; a network game is paced by
/// [`net_period_ms`] (S-0201 claim 17).
pub fn period_ms(speed: u8) -> i64 {
    match speed {
        // spec: S-0201 claim 5 (our engine paces index 0 at a fixed 8 ms)
        0 => 8,
        // spec: S-0201 claims 2 and 4 (s pacing units of 16 ms)
        s => 16 * i64::from(s.min(6)),
    }
}

/// The paced period of a network game's cycle at game-speed index `speed`,
/// in milliseconds: ⌊1000 / cap(s)⌋ (S-0201 claim 17 and Formulas F5, our
/// engine's pacing). The client paces a network game's ticks by it from the
/// start at the room's index and from the cycle after a speed order at the
/// new one, and the relay works out the drop grace period in ticks from it
/// (M9 N5).
pub fn net_period_ms(speed: u8) -> i64 {
    // spec: S-0201 claim 17 and Constants (cap of the agreed tick rate for indices 0 to 6: 60, 45, 30, 20, 15, 12 and 10 ticks per second)
    const CAP: [i64; 7] = [60, 45, 30, 20, 15, 12, 10];
    // spec: S-0201 Formulas F5 (P_net = ⌊1000 / A⌋ ms, in whole milliseconds) and claim 17, Our engine (A = cap(s) for the index in force: no start at 30, no 256-tick schedule, no slowest-machine rate C)
    1000 / CAP[usize::from(speed.min(6))]
}

/// The values and ranges the screen offers, read from the rules by the
/// client.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetupRules {
    /// The default credits setting offered (S-0412 Import mapping).
    pub money: i32,
    /// Credits slider minimum, maximum and step (S-0412 Import mapping).
    pub money_range: (i32, i32, i32),
    /// The default unit-count setting offered.
    pub units: i32,
    /// Unit-count minimum and maximum.
    pub units_range: (i32, i32),
    /// The bases setting (S-0412 claim 1: no lobby control).
    pub bases: bool,
    /// Defaults offered for short game, superweapons, crates, build off
    /// ally and redeploy (S-0412 Import mapping).
    pub flags: [bool; 5],
    /// The game-speed index the control starts at (S-0201 claim 7).
    pub game_speed: u8,
    /// The countries offered (S-0412 claim 15), in registration order.
    pub countries: Vec<String>,
    /// Optional display names parallel to [`Self::countries`]; falls back to the
    /// raw rule ID when empty or unmapped.
    pub country_names: Vec<String>,
    /// Display names of active named mod Lua AIs (`MOD_ID_BASE + i`), in load order.
    pub mod_ais: Vec<String>,
    /// The swatch of each colour slot 0 … 7 (S-0103 claim 10).
    pub colours: Vec<Rgba>,
}

impl SetupRules {
    /// Display label for country index `idx`, falling back to the raw rule ID.
    pub fn country_label(&self, idx: usize) -> Option<&str> {
        self.country_names
            .get(idx)
            .filter(|s| !s.is_empty())
            .or_else(|| self.countries.get(idx))
            .map(String::as_str)
    }
}

/// A map the screen offers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MapEntry {
    /// What the screen shows (never a stock map's name in tests or docs).
    pub label: String,
    /// The number of start positions (S-0009 claim 23).
    pub starts: u32,
}

/// Who plays a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SlotKind {
    /// A person: in a skirmish the person at this machine, in a network
    /// room the member who took the row.
    Human,
    /// An AI house (S-0412 claim 12).
    Ai,
    /// Nobody.
    Closed,
}

/// One row of the player list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    /// Who plays it.
    pub kind: SlotKind,
    /// An index into [`SetupRules::countries`], `None` for random
    /// (S-0412 claim 6).
    pub country: Option<usize>,
    /// A colour slot 0 … 7, `None` for random (S-0412 claim 7).
    pub colour: Option<u8>,
    /// Team 1 … [`TEAMS`], `None` for no team (S-0412 claim 8).
    pub team: Option<u8>,
    /// A start position (0-based entry of the start list, S-0009 claim
    /// 17), `None` for random (S-0009 claim 19).
    pub start: Option<u32>,
    /// A computer row's script and difficulty (our own AI, #449; not a
    /// setting of the original's lobby). A person's row keeps the default.
    #[serde(default)]
    pub ai: AiSeat,
}

impl Slot {
    /// A closed row, every choice on random or none.
    pub const fn closed() -> Self {
        Self {
            kind: SlotKind::Closed,
            country: None,
            colour: None,
            team: None,
            start: None,
            ai: AiSeat::DEFAULT,
        }
    }
}

/// The yes/no settings of the screen.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag {
    /// Short game (S-0414 claim 2).
    ShortGame = 0,
    /// Superweapons (S-0412 claim 9).
    Superweapons = 1,
    /// Crates (S-0412 claim 10).
    Crates = 2,
    /// Build off ally (S-0406 claim 4).
    BuildOffAlly = 3,
    /// Redeploy (S-0415 claim 9).
    Redeploy = 4,
}

const FLAGS: [(Flag, &str); 5] = [
    (Flag::ShortGame, "Short game"),
    (Flag::Superweapons, "Superweapons"),
    (Flag::Crates, "Crates"),
    (Flag::BuildOffAlly, "Build off ally"),
    (Flag::Redeploy, "Redeploy"),
];

/// Presentation and defaults from a verified package, in declaration order.
/// Only the resolved values travel with the setup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModOption {
    /// Owner, key and allowed values.
    pub constraint: Constraint,
    /// Human-readable name.
    pub label: String,
    /// Optional explanation of the effect.
    pub description: Option<String>,
    /// The value restored by Reset.
    pub default: Value,
    /// Display names parallel to enum IDs, empty for other types.
    pub choice_labels: Vec<String>,
}

/// The screen's state.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Setup {
    /// The chosen map, an index into the maps offered.
    pub map: usize,
    /// The player rows.
    pub slots: [Slot; MAX_SLOTS],
    /// The credits setting.
    pub credits: i32,
    /// The unit-count setting.
    pub units: i32,
    /// The yes/no settings, by [`Flag`].
    pub flags: [bool; 5],
    /// The speed control's position 0 (slowest) … 6 (fastest).
    pub speed: u8,
    /// Our own rules patch layer *Pathing and other fixes* (M8 step C7,
    /// `glasnost_rules::layers`): not a setting of the original's lobby.
    /// In a network room the host sets it, like the game-wide values.
    pub fixes: bool,
    /// Canonical match inputs, including the values left at their defaults.
    #[serde(default)]
    pub mod_options: ModOptions,
    /// The selected map is the shared generated layout bound to these values.
    #[serde(default)]
    pub option_layout_selected: bool,
}

/// The label of the setup screen's *Dummy mode* box (#439).
// nocite: our own setup screen's label (#439)
pub const DUMMY_NAME: &str = "Dummy mode";

/// Whether a new setup starts with *Pathing and other fixes* on: the main
/// session's decision of 2026-10-25 (docs/m8-plan.md). The measurement
/// tools build their setups with it off.
// nocite: our own client setting (the main session's decision, docs/m8-plan.md)
pub const FIXES_BY_DEFAULT: bool = true;

/// Why the setup cannot start yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    /// No map to play.
    NoMap,
    /// Fewer than two players.
    TooFewPlayers,
    /// More players than the map has start positions.
    TooManyPlayers,
    /// Two players chose the same start position.
    SameStart,
    /// Two players chose the same colour.
    SameColour,
    /// A country index outside the list.
    NoCountry,
    /// A watch game whose computers are all on one team.
    AllAllied,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::NoMap => "No multiplayer map found",
            Self::TooFewPlayers => "At least two players are needed",
            Self::TooManyPlayers => "More players than start positions",
            Self::SameStart => "Two players share a start position",
            Self::SameColour => "Two players share a colour",
            Self::NoCountry => "Unknown country",
            Self::AllAllied => "Computers on one team cannot end the game",
        })
    }
}

/// The values the client turns into a game: the lobby side of
/// [`setup::skirmish`] and [`setup::resolve_lobby`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lobby {
    /// The players in house order.
    pub players: Vec<Player>,
    /// Their random choices, in the same order.
    pub choices: Vec<LobbyChoice>,
    /// The game-wide settings.
    pub settings: Settings,
    /// The unit-count setting.
    pub unit_count: i32,
    /// The bases setting.
    pub bases: bool,
    /// The game-speed index.
    pub game_speed: u8,
    /// The map index.
    pub map: usize,
    /// Our own rules patch layers the game's rules are resolved with (M8
    /// step C7).
    pub layers: Layers,
    /// Our own skirmish dummy mode (#439, [`GameSetup::dummy`]).
    pub dummy: bool,
    /// Our own AI's script and difficulty for each player, in house order
    /// ([`GameSetup::ai`], #449): a person's entry is the default.
    pub ai: Vec<AiSeat>,
    /// Resolved inputs to freeze before running any mod scripts.
    pub mod_options: ModOptions,
}

/// The name of the house of the person (the client renames it as it
/// likes).
pub const HUMAN_NAME: &str = "Player";

/// The name of the n-th person's house (0-based) in a game of several
/// persons: [`HUMAN_NAME`], "Player 2", …
pub fn person_name(n: usize) -> String {
    if n == 0 {
        HUMAN_NAME.into()
    } else {
        format!("{HUMAN_NAME} {}", n + 1)
    }
}

/// The name of the n-th AI house (0-based): "Computer", "Computer 2", …
pub fn ai_name(n: usize) -> String {
    if n == 0 {
        "Computer".into()
    } else {
        format!("Computer {}", n + 1)
    }
}

/// Steps `v` by `d` through `0 .. n` with an extra "random" state (`None`)
/// before 0.
fn cycle_opt(v: Option<usize>, d: i32, n: usize) -> Option<usize> {
    let states = n as i32 + 1;
    let i = v.map_or(0, |x| x as i32 + 1);
    let j = (i + d).rem_euclid(states);
    if j == 0 { None } else { Some(j as usize - 1) }
}

/// The player rows a map offers (S-0412 claim 15): its start-waypoint
/// count (`MapEntry::starts`, S-0009 claim 23), at most [`MAX_SLOTS`].
/// Listed maps have at least two starts, so the random-map player-count
/// fallback for a count of zero never applies; with no map, every row.
pub fn rows(map: Option<&MapEntry>) -> usize {
    map.map_or(MAX_SLOTS, |m| (m.starts as usize).min(MAX_SLOTS))
}

impl Setup {
    /// The screen's first state: the person in slot 1, one AI in slot 2,
    /// every value at the rules' default.
    pub fn new(rules: &SetupRules) -> Self {
        let mut slots = [Slot::closed(); MAX_SLOTS];
        slots[0].kind = SlotKind::Human;
        slots[1].kind = SlotKind::Ai;
        Self {
            map: 0,
            slots,
            credits: rules.money,
            units: rules.units,
            flags: rules.flags,
            // spec: S-0201 claim 7 (position p sets index 6 − p)
            speed: 6 - rules.game_speed.min(6),
            fixes: FIXES_BY_DEFAULT,
            mod_options: ModOptions::default(),
            option_layout_selected: false,
        }
    }

    /// Keep a player's standard settings intact when switching modes.
    pub(crate) fn effective(&self, deathmatch: bool) -> Self {
        let mut s = self.clone();
        if deathmatch {
            for slot in &mut s.slots {
                slot.team = None;
                slot.ai = AiSeat::DEFAULT;
            }
            s.credits = glasnost_sim::deathmatch::BUDGET;
            s.units = 0;
            s.flags.fill(false);
        }
        s
    }

    /// The game-speed index of the speed control (S-0201 claim 7).
    pub fn game_speed(&self) -> u8 {
        // spec: S-0201 claim 7 (seven positions, slowest to fastest, set indices 6 … 0)
        6 - self.speed.min(6)
    }

    /// The occupied slots.
    pub fn players(&self) -> impl Iterator<Item = (usize, &Slot)> {
        self.slots
            .iter()
            .enumerate()
            .filter(|(_, s)| s.kind != SlotKind::Closed)
    }

    /// Why the setup cannot start, if it cannot.
    pub fn problem(&self, rules: &SetupRules, maps: &[MapEntry]) -> Option<Problem> {
        self.check(rules.countries.len(), maps.get(self.map))
    }

    /// Why the setup cannot start on `map` with `countries` countries
    /// offered, if it cannot ([`Setup::problem`] without the rest of the
    /// rules, for the network lobby, which knows only these two).
    pub fn check(&self, countries: usize, map: Option<&MapEntry>) -> Option<Problem> {
        let Some(map) = map else {
            return Some(Problem::NoMap);
        };
        let n = self.players().count();
        if n < 2 {
            return Some(Problem::TooFewPlayers);
        }
        if n as u32 > map.starts {
            return Some(Problem::TooManyPlayers);
        }
        let ps: Vec<&Slot> = self.players().map(|(_, s)| s).collect();
        for (i, a) in ps.iter().enumerate() {
            if a.country.is_some_and(|c| c >= countries) {
                return Some(Problem::NoCountry);
            }
            for b in &ps[i + 1..] {
                if a.start.is_some() && a.start == b.start {
                    return Some(Problem::SameStart);
                }
                // spec: S-0412 claim 7 (a slot fixed by one player is not free for another)
                if a.colour.is_some() && a.colour == b.colour {
                    return Some(Problem::SameColour);
                }
            }
        }
        if self.watching() {
            // spec: S-0412 claim 8 (players with the same lobby team number start allied; no team is no team) and S-0414 claim 6 (the end test runs only after a defeat, and the game ends when no hostile pair remains)
            // design: watch mode (lead request 2026-11-02, an extra not in the original): computers all on one team start with no hostile pair, so no one would be watched to win; such a watch game is refused
            let first = ps.first().and_then(|s| s.team);
            if first.is_some() && ps.iter().all(|s| s.team == first) {
                return Some(Problem::AllAllied);
            }
        }
        None
    }

    /// Whether this setup starts a watch game: players, none of them a
    /// person's (S-0412 Terms, *human participant*).
    ///
    /// design: watch mode (lead request 2026-11-02, an extra not in the
    /// original): the game is played by computers only and watched.
    pub fn watching(&self) -> bool {
        self.players().next().is_some() && self.players().all(|(_, s)| s.kind == SlotKind::Ai)
    }

    /// Gives every occupied row whose colour is on "random", person or
    /// computer, its colour slot (S-0412 claim 7), in increasing row order
    /// (S-0009 claim 19, our engine's rule for a network game), from a
    /// stream of its own seeded from `seed`. The network room does this at
    /// the start, before [`Setup::house_order`], because a person's place in
    /// the house order follows the slot it was given (S-0009 claim 19). Our
    /// lobby has no observer rows, so every occupied row draws. With at
    /// most eight rows and the fixed colours distinct ([`Setup::check`]),
    /// every row finds a free slot.
    pub fn resolve_colours(&mut self, seed: u32) {
        // nocite: our own netcode (the room's colour draws take a stream of their own, seeded one above the game seed, so that they do not repeat the lobby stream's country draws; S-0412 claim 7 leaves how the setup draws to our engine)
        let mut rng = glasnost_sim::rng::Rng::new(seed.wrapping_add(1));
        // spec: S-0412 claim 7 (a slot is free when no player has it fixed and no player resolved earlier was given it)
        let mut taken: Vec<u8> = self.players().filter_map(|(_, s)| s.colour).collect();
        let rows: Vec<usize> = self
            .players()
            .filter(|(_, s)| s.colour.is_none())
            .map(|(i, _)| i)
            .collect();
        // spec: S-0009 claim 19 (every player on "random", person or computer, draws in increasing lobby-slot order, design)
        for i in rows {
            // spec: S-0412 claim 7 (the first free draw of R(0, 7)); the half-span switch cannot change a draw over 0 … 7 (S-0202 claim 5)
            if let Some(c) = setup::draw_colour(&mut rng, &taken, true) {
                taken.push(c);
                self.slots[i].colour = Some(c);
            }
        }
    }

    /// The occupied rows in house order (S-0009 claim 19): the persons in
    /// increasing order of their colour slot, the earlier row first on a
    /// tie (design), then the computer rows in row order. A person whose
    /// colour was on "random" is placed by the slot it was given, as if it
    /// had chosen it, so a setup of several persons is resolved first
    /// ([`Setup::resolve_colours`], as the network room does). A person
    /// still on "random" comes after those with a slot; that arises only
    /// with one person, as in a skirmish, whose order is the row order.
    /// Observers would come between the persons and the computers (S-0009
    /// claim 19, design); our lobby has none.
    pub fn house_order(&self) -> Vec<usize> {
        let mut persons: Vec<(Option<u8>, usize)> = self
            .players()
            .filter(|(_, s)| s.kind == SlotKind::Human)
            .map(|(i, s)| (s.colour, i))
            .collect();
        // spec: S-0009 claim 19 (persons by increasing colour slot, a given slot as if chosen; ties to the earlier lobby slot, design; every person's house before every computer player's)
        persons.sort_by_key(|&(c, i)| (c.is_none(), c, i));
        persons
            .into_iter()
            .map(|(_, i)| i)
            // spec: S-0009 claim 19 (then the computer players in lobby-slot order)
            .chain(
                self.players()
                    .filter(|(_, s)| s.kind == SlotKind::Ai)
                    .map(|(i, _)| i),
            )
            .collect()
    }

    /// The lobby values of this setup (S-0412 claim 1), the players in
    /// house order ([`Setup::house_order`]).
    pub fn lobby(&self, rules: &SetupRules, maps: &[MapEntry]) -> Result<Lobby, Problem> {
        if let Some(p) = self.problem(rules, maps) {
            return Err(p);
        }
        let mut players = Vec::new();
        let mut choices = Vec::new();
        let mut seats = Vec::new();
        let mut ais = 0;
        let mut persons = 0;
        for i in self.house_order() {
            let s = &self.slots[i];
            let ai = s.kind == SlotKind::Ai;
            let name = if ai {
                ais += 1;
                ai_name(ais - 1)
            } else {
                persons += 1;
                person_name(persons - 1)
            };
            players.push(Player {
                name,
                // A random country is resolved by resolve_lobby; the
                // placeholder is overwritten there (S-0412 claim 6).
                country: s
                    .country
                    .and_then(|c| rules.countries.get(c))
                    .or(rules.countries.first())
                    .cloned()
                    .unwrap_or_default(),
                // spec: S-0009 claim 19 (no start position chosen: random)
                start: s.start,
                // spec: S-0412 claim 12 (AI houses take the computer slots)
                ai,
                values: HouseValues {
                    // spec: S-0412 claim 8 (lobby team)
                    team: s.team,
                    handicap: None,
                    colour: s.colour,
                    observer: false,
                },
            });
            choices.push(LobbyChoice {
                // spec: S-0412 claims 6 and 7 (random country, random colour)
                country: s.country.is_none(),
                colour: s.colour.is_none(),
            });
            // design: own AI (#449): a computer row's script and difficulty; a person's row has none
            seats.push(if ai {
                scripts::known_with_mods(s.ai, rules.mod_ais.len())
            } else {
                AiSeat::DEFAULT
            });
        }
        let f = |x: Flag| Some(self.flags[x as usize]);
        Ok(Lobby {
            players,
            choices,
            // spec: S-0412 claim 1 (the lobby's setup values)
            settings: Settings {
                credits: Some(self.credits),
                short_game: f(Flag::ShortGame),
                superweapons: f(Flag::Superweapons),
                crates: f(Flag::Crates),
                build_off_ally: f(Flag::BuildOffAlly),
                redeploy: f(Flag::Redeploy),
                // spec: S-0412 claim 1 (bridge destruction is always on in a skirmish; no lobby control)
                bridge_destruction: Some(true),
                mode: Default::default(),
                houses: Vec::new(),
                // spec: S-0213 claim 15 (Network games: the app's net_begin marks a network game; the lobby's own settings are a skirmish's)
                network: false,
            },
            unit_count: self.units,
            // spec: S-0412 claim 1 (the bases setting has no lobby control)
            bases: rules.bases,
            game_speed: self.game_speed(),
            map: self.map,
            layers: Layers {
                play_fixes: self.fixes,
            },
            // design: #439 (the skirmish screen's shell sets dummy mode; a room's setup never has it)
            dummy: false,
            ai: seats,
            mod_options: self.mod_options.clone(),
        })
    }

    /// Construct a canonical pinned campaign mission setup (`#631`): map `0`,
    /// zero global credits and unit count, `short_game = false`, `crates = false`,
    /// standard shared defaults for other flags and speed, `fixes = FIXES_BY_DEFAULT`,
    /// and `option_layout_selected = false`.
    // nocite: design #631 canonical pinned campaign Setup constructor
    pub fn mission_pinned(
        rules: &SetupRules,
        slots: [Slot; MAX_SLOTS],
        mod_options: ModOptions,
    ) -> Self {
        let mut flags = rules.flags;
        flags[Flag::ShortGame as usize] = false;
        flags[Flag::Crates as usize] = false;
        Self {
            map: 0,
            slots,
            credits: 0,
            units: 0,
            flags,
            speed: 6 - rules.game_speed.min(6),
            fixes: FIXES_BY_DEFAULT,
            mod_options,
            option_layout_selected: false,
        }
    }

    /// Whether `script` is a built-in AI script or an active named mod AI
    /// within `0..mod_ai_count.min(MAX_MOD_AIS)`.
    // nocite: design #631 strict named-AI script check without fallback
    pub fn is_known_ai_script(script: u8, mod_ai_count: usize) -> bool {
        let capped = mod_ai_count.min(scripts::MAX_MOD_AIS);
        scripts::entry(script).is_some()
            || scripts::mod_ai_index(script).is_some_and(|i| i < capped)
    }

    /// Reject any occupied AI slot whose script ID is unknown or out of range
    /// for `rules.mod_ais` instead of silently clamping to the default AI.
    // nocite: design #631 strict AI script validation for mission setups
    pub fn check_strict_ai_scripts(&self, rules: &SetupRules) -> Result<(), String> {
        let mod_ai_count = rules.mod_ais.len();
        for (i, slot) in self.players() {
            if slot.kind == SlotKind::Ai && !Self::is_known_ai_script(slot.ai.script, mod_ai_count)
            {
                return Err(format!(
                    "unknown or unavailable AI script id {} on slot {}",
                    slot.ai.script,
                    i + 1
                ));
            }
        }
        Ok(())
    }

    /// Strict variant of [`Setup::lobby`] that rejects any unknown or
    /// out-of-range AI script ID instead of silently falling back to default.
    // nocite: design #631 strict lobby builder rejecting unknown AI indices
    pub fn lobby_strict(&self, rules: &SetupRules, maps: &[MapEntry]) -> Result<Lobby, String> {
        self.check_strict_ai_scripts(rules)?;
        self.lobby(rules, maps).map_err(|p| p.to_string())
    }

    /// Build a pinned campaign mission [`Lobby`] (`#631`): enforces strict AI
    /// script resolution, rejects generated option layouts, and pins
    /// `bases = false`, `unit_count = 0`, `credits = Some(0)`,
    /// `short_game = Some(false)`, `crates = Some(false)`, and `dummy = false`.
    // nocite: design #631 pinned campaign mission Lobby builder
    pub fn mission_lobby(&self, rules: &SetupRules, maps: &[MapEntry]) -> Result<Lobby, String> {
        if self.option_layout_selected {
            return Err("campaign mission cannot use a generated option layout".into());
        }
        let mut lobby = self.lobby_strict(rules, maps)?;
        lobby.bases = false;
        lobby.unit_count = 0;
        lobby.settings.credits = Some(0);
        lobby.settings.short_game = Some(false);
        lobby.settings.crates = Some(false);
        lobby.dummy = false;
        Ok(lobby)
    }

    /// Reset any seat whose AI script is no longer offered (for example after
    /// disabling or replacing a mod) back to the default script.
    pub fn sanitize_scripts(&mut self, rules: &SetupRules) {
        let count = rules.mod_ais.len();
        for slot in &mut self.slots {
            slot.ai = scripts::known_with_mods(slot.ai, count);
        }
    }

    /// Makes map `index` of `maps` the chosen map (nothing for an index
    /// outside them): start positions past its count become random, and
    /// computer rows past its rows are emptied.
    pub fn choose_map(&mut self, index: usize, maps: &[MapEntry]) {
        let Some(m) = maps.get(index) else {
            return;
        };
        self.map = index;
        // Start positions past the new map's count become random.
        let starts = m.starts;
        for s in &mut self.slots {
            if s.start.is_some_and(|x| x >= starts) {
                s.start = None;
            }
        }
        // spec: S-0412 claim 15 (computer rows beyond the new map's row count are emptied and hidden)
        let rows = rows(Some(m));
        for s in self.slots.iter_mut().skip(rows) {
            if s.kind == SlotKind::Ai {
                *s = Slot::closed();
            }
        }
    }

    /// Applies one step of a control, a row's colour or start passing over
    /// the values another occupied row holds (the network room's
    /// selectors, which the relay refuses a taken value: design: net
    /// (#508)). The step ends on a free value or on random.
    pub fn apply_free(&mut self, hit: &SetupHit, rules: &SetupRules, maps: &[MapEntry]) {
        let value: fn(&Slot) -> Option<u32> = match *hit {
            SetupHit::Colour(..) => |s| s.colour.map(u32::from),
            SetupHit::Start(..) => |s| s.start,
            _ => return self.apply(hit, rules, maps),
        };
        let (SetupHit::Colour(i, _) | SetupHit::Start(i, _)) = *hit else {
            return;
        };
        let held: Vec<u32> = self
            .players()
            .filter(|(j, _)| *j != i)
            .filter_map(|(_, s)| value(s))
            .collect();
        // Each step passes at most one held value, so this many reach a
        // free one or random.
        for _ in 0..=held.len() {
            self.apply(hit, rules, maps);
            if value(&self.slots[i]).is_none_or(|v| !held.contains(&v)) {
                return;
            }
        }
    }

    /// Applies one step of a control.
    pub fn apply(&mut self, hit: &SetupHit, rules: &SetupRules, maps: &[MapEntry]) {
        self.sanitize_scripts(rules);
        let step = |v: i32, d: i32, lo: i32, hi: i32, s: i32| {
            v.saturating_add(d.saturating_mul(s.max(1)))
                .clamp(lo, hi.max(lo))
        };
        match *hit {
            SetupHit::Map(d) if !maps.is_empty() => {
                let i = (self.map as i32 + d).rem_euclid(maps.len() as i32) as usize;
                self.choose_map(i, maps);
            }
            SetupHit::Kind(0, d) if d != 0 => {
                // design: watch mode (lead request 2026-11-02, an extra not in the original): the first row is the person's or a computer's; with no person's row the game is watched
                self.slots[0].kind = match self.slots[0].kind {
                    SlotKind::Human => SlotKind::Ai,
                    _ => SlotKind::Human,
                };
            }
            SetupHit::Kind(i, d) if i > 0 => {
                // Every other row is a computer's or closed (interim UI rule).
                let order = [SlotKind::Ai, SlotKind::Closed];
                let k = order
                    .iter()
                    .position(|k| *k == self.slots[i].kind)
                    .unwrap_or(0) as i32;
                self.slots[i].kind = order[(k + d).rem_euclid(2) as usize];
            }
            SetupHit::Country(i, d) => {
                let s = &mut self.slots[i];
                s.country = cycle_opt(s.country, d, rules.countries.len());
            }
            SetupHit::Colour(i, d) => {
                let s = &mut self.slots[i];
                s.colour = cycle_opt(s.colour.map(usize::from), d, 8).map(|c| c as u8);
            }
            SetupHit::Team(i, d) => {
                let s = &mut self.slots[i];
                s.team = cycle_opt(s.team.map(|t| t as usize - 1), d, TEAMS as usize)
                    .map(|t| t as u8 + 1);
            }
            SetupHit::Start(i, d) => {
                let n = maps.get(self.map).map_or(0, |m| m.starts) as usize;
                let s = &mut self.slots[i];
                s.start = cycle_opt(s.start.map(|x| x as usize), d, n).map(|x| x as u32);
            }
            SetupHit::Script(i, d) => {
                // design: own AI (#449): the registry's scripts plus active named mod AIs, round
                let s = &mut self.slots[i];
                let ids: Vec<u8> = offered_scripts(rules).collect();
                let n = ids.len() as i32;
                let k = ids.iter().position(|&id| id == s.ai.script).unwrap_or(0) as i32;
                s.ai.script = ids[(k + d).rem_euclid(n) as usize];
            }
            SetupHit::Difficulty(i, d) => {
                // design: own AI (#449): easy, normal, hard, round
                let s = &mut self.slots[i];
                let all = AiDifficulty::ALL;
                let k = all.iter().position(|x| *x == s.ai.difficulty).unwrap_or(1) as i32;
                s.ai.difficulty = all[(k + d).rem_euclid(all.len() as i32) as usize];
            }
            SetupHit::Credits(d) => {
                let (lo, hi, st) = rules.money_range;
                self.credits = step(self.credits, d, lo, hi, st);
            }
            SetupHit::Units(d) => {
                let (lo, hi) = rules.units_range;
                self.units = step(self.units, d, lo, hi, 1);
            }
            SetupHit::Toggle(f) => self.flags[f as usize] ^= true,
            SetupHit::Fixes => self.fixes ^= true,
            SetupHit::Speed(d) => self.speed = (self.speed as i32 + d).clamp(0, 6) as u8,
            _ => {}
        }
    }

    /// Draws the screen and lays out its targets.
    pub fn view(
        &self,
        size: (i32, i32),
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
    ) -> (DrawList, Targets<SetupHit>) {
        self.view_framed(size, rules, maps, hover, None)
    }

    /// The panel of the screen in a window of `size` (our own layout).
    pub fn panel_rect(size: (i32, i32)) -> Rect {
        let (w, h) = size;
        Rect::new(
            (w - 620).max(0) / 2,
            (h - 440).max(0) / 2,
            620.min(w),
            440.min(h),
        )
    }

    /// Draws the screen as a skirmish (`room` none) or as a network room,
    /// where the rows carry the members' names and ready marks and only
    /// what this member may change has targets.
    pub fn view_framed(
        &self,
        size: (i32, i32),
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
        room: Option<&RoomFrame>,
    ) -> (DrawList, Targets<SetupHit>) {
        let (d, t, _, _) =
            self.draw_scrolled(size, SafeArea::ZERO, rules, maps, hover, room, None, 0);
        (d, t)
    }

    /// Draws the screen as a skirmish or network room with vertical `scroll`
    /// (used on compact viewports), returning scroll bounds and any inline
    /// room chat input box rectangle.
    pub fn view_framed_scrolled(
        &self,
        size: (i32, i32),
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
        room: Option<&RoomFrame>,
        scroll: i32,
    ) -> (DrawList, Targets<SetupHit>, ScrollMetrics, Option<Rect>) {
        self.view_framed_safe(size, SafeArea::ZERO, rules, maps, hover, room, scroll)
    }

    /// Draws the screen as a skirmish or network room with vertical `scroll`
    /// and device `safe` insets.
    #[allow(clippy::too_many_arguments)]
    pub fn view_framed_safe(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
        room: Option<&RoomFrame>,
        scroll: i32,
    ) -> (DrawList, Targets<SetupHit>, ScrollMetrics, Option<Rect>) {
        self.draw_scrolled(size, safe, rules, maps, hover, room, None, scroll)
    }

    /// Draws the skirmish screen with the map picker's parts (design: map
    /// picker (lead's request 2026-11-13)): a **Choose map** button and the
    /// chosen map's preview, which open the picker; with no map left by the
    /// picker's search and filters, the screen says so and cannot start.
    pub fn view_listed(
        &self,
        size: (i32, i32),
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
        list: &Listed<'_>,
    ) -> (DrawList, Targets<SetupHit>) {
        let (d, t, _, _) = self.draw_scrolled(
            size,
            SafeArea::ZERO,
            rules,
            maps,
            hover,
            None,
            Some(list),
            0,
        );
        (d, t)
    }

    /// Draws the skirmish screen with vertical `scroll` (used on compact
    /// viewports), returning scroll bounds alongside the draw list and targets.
    pub fn view_listed_scrolled(
        &self,
        size: (i32, i32),
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
        list: &Listed<'_>,
        scroll: i32,
    ) -> (DrawList, Targets<SetupHit>, ScrollMetrics) {
        self.view_listed_safe(size, SafeArea::ZERO, rules, maps, hover, list, scroll)
    }

    /// Draws the skirmish screen with vertical `scroll` and device `safe` insets.
    #[allow(clippy::too_many_arguments)]
    pub fn view_listed_safe(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
        list: &Listed<'_>,
        scroll: i32,
    ) -> (DrawList, Targets<SetupHit>, ScrollMetrics) {
        let (d, t, m, _) =
            self.draw_scrolled(size, safe, rules, maps, hover, None, Some(list), scroll);
        (d, t, m)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_scrolled(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
        room: Option<&RoomFrame>,
        list: Option<&Listed<'_>>,
        scroll: i32,
    ) -> (DrawList, Targets<SetupHit>, ScrollMetrics, Option<Rect>) {
        if geom::is_compact(size) {
            return self.draw_compact(
                size,
                safe.clamp_to(size),
                rules,
                maps,
                hover,
                room,
                list,
                scroll,
            );
        }
        let (d, t) = self.draw_desktop(size, rules, maps, hover, room, list);
        (d, t, ScrollMetrics::default(), None)
    }

    fn draw_desktop(
        &self,
        size: (i32, i32),
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
        room: Option<&RoomFrame>,
        list: Option<&Listed<'_>>,
    ) -> (DrawList, Targets<SetupHit>) {
        let mut d = DrawList::new();
        let mut t = Targets::new();
        let (w, h) = size;
        d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
        let outer = Self::panel_rect(size);
        let dm = list.is_some_and(|l| l.deathmatch);
        let title = if dm {
            "DEATHMATCH  /  FREE FOR ALL"
        } else {
            room.map_or("SKIRMISH SETUP", |r| r.title.as_str())
        };
        widget::panel(&mut d, outer, Some(title));
        let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
        // In a room only the host changes the map and the game-wide values.
        let game_wide = room.is_none_or(|r| r.host);
        let choice = |d: &mut DrawList,
                      t: &mut Targets<SetupHit>,
                      r: Rect,
                      label: &str,
                      value: &str,
                      mk: &dyn Fn(i32) -> SetupHit| {
            let (a, b) = widget::choice(d, r, label, value, game_wide);
            if game_wide {
                t.push_choice(a, mk(-1), b, mk(1));
            }
        };
        let x0 = outer.x + 10;
        let mut y = outer.y + 24;
        let matched = list.is_none_or(|l| l.any);
        let map_label = match maps.get(self.map) {
            Some(m) if matched => format!("{} ({} starts)", m.label, m.starts),
            Some(_) => "(no map matches)".to_owned(),
            None => "(none)".to_owned(),
        };
        let map_width = if self.mod_options.is_empty() {
            600
        } else {
            494
        };
        match list {
            None => choice(
                &mut d,
                &mut t,
                Rect::new(x0, y, map_width, 16),
                "Map",
                &map_label,
                &SetupHit::Map,
            ),
            Some(_) => {
                // design: map picker (lead's request 2026-11-13): the arrows step through the picker's list; a button opens it
                let r = Rect::new(x0, y, map_width - 106, 16);
                let (a, b) = widget::choice(&mut d, r, "Map", &map_label, matched);
                if matched {
                    t.push_choice(a, SetupHit::Map(-1), b, SetupHit::Map(1));
                }
                let open = Rect::new(x0 + map_width - 100, y, 100, 16);
                widget::button(&mut d, open, "Choose map", hot(open), true);
                t.push(open, SetupHit::OpenMaps);
            }
        }
        if !self.mod_options.is_empty() {
            let button = Rect::new(x0 + 500, y, 100, 16);
            widget::button(&mut d, button, "Mod options", hot(button), true);
            t.push(button, SetupHit::ModOptions);
        }
        y += 24;
        // Player table header.
        // design: own AI (#449): the script and difficulty columns of a computer row, after the original's columns (narrowed for them)
        let cols = [
            (0, 70, "Player"),
            (74, 120, "Country"),
            (198, 80, "Colour"),
            (282, 62, "Team"),
            (348, 80, "Start"),
            (446, 76, "Script"),
            (526, 74, "Difficulty"),
        ];
        for (cx, cw, name) in cols {
            if dm && matches!(name, "Team" | "Difficulty") {
                continue;
            }
            d.text_left(Rect::new(x0 + cx, y, cw, 12), name, colour::DIM);
        }
        y += 14;
        // spec: S-0412 claim 15 (only the map's player rows are shown)
        for (i, s) in self.slots.iter().enumerate().take(rows(maps.get(self.map))) {
            let row = Rect::new(x0, y, 600, 16);
            d.fill(
                row,
                if i % 2 == 0 {
                    colour::PANEL
                } else {
                    colour::RAISED
                },
            );
            let name = room.and_then(|r| r.names[i].as_deref());
            let kind = match s.kind {
                SlotKind::Human if room.is_some() => name.unwrap_or("Open"),
                SlotKind::Human => "You",
                SlotKind::Ai => "AI",
                SlotKind::Closed => "Closed",
            };
            let r = Rect::new(x0, y, 70, 16);
            // In a skirmish every row's kind is set (the first row's to the
            // person or a computer, for a watch game); in a room the host
            // sets the kind of every row nobody has taken.
            let kind_editable = match room {
                None => true,
                Some(f) => f.host && name.is_none(),
            };
            if !kind_editable {
                let mine = room.is_none_or(|f| f.mine == Some(i));
                let ink = if mine { colour::ACCENT } else { colour::TEXT };
                d.text_left(r, &crate::font::fit(kind, r.w), ink);
            } else {
                let (a, b) = widget::choice(&mut d, r, "", kind, true);
                t.push_choice(a, SetupHit::Kind(i, -1), b, SetupHit::Kind(i, 1));
            }
            if let Some(f) = room {
                let (mark, ink) = if f.host_row == Some(i) {
                    ("Host", colour::ACCENT)
                } else if f.ready[i] {
                    ("Ready", colour::GOOD)
                } else if name.is_some() {
                    ("Not ready", colour::DIM)
                } else {
                    ("", colour::DIM)
                };
                d.text_left(Rect::new(x0 + 500, y, 98, 16), mark, ink);
            }
            // In a room a member sets its own row, the host the computers'.
            let editable =
                room.is_none_or(|f| f.mine == Some(i) || (f.host && s.kind == SlotKind::Ai));
            if s.kind != SlotKind::Closed {
                let country = s
                    .country
                    .and_then(|c| rules.country_label(c))
                    .unwrap_or("Random");
                let colour_name = s
                    .colour
                    .map_or("Random".to_owned(), |c| format!("Slot {}", c + 1));
                let team = s.team.map_or("None".to_owned(), |c| format!("Team {c}"));
                let start = s
                    .start
                    .map_or("Random".to_owned(), |c| format!("Start {}", c + 1));
                let mut cells: Vec<Cell> = vec![
                    (74, 120, country.to_owned(), SetupHit::Country),
                    (198, 80, colour_name, SetupHit::Colour),
                    (282, 62, team, SetupHit::Team),
                    (348, 80, start, SetupHit::Start),
                ];
                if dm {
                    cells.retain(|(cx, ..)| *cx != 282);
                    if s.kind == SlotKind::Ai {
                        d.text_left(
                            Rect::new(x0 + 446, y, 150, 16),
                            "Deathmatch",
                            colour::ACCENT,
                        );
                    }
                } else if s.kind == SlotKind::Ai {
                    let script = script_label(s.ai.script, rules, room);
                    cells.push((446, 76, script.to_owned(), SetupHit::Script));
                    cells.push((
                        526,
                        74,
                        s.ai.difficulty.name().to_owned(),
                        SetupHit::Difficulty,
                    ));
                }
                for (cx, cw, value, mk) in cells {
                    let r = Rect::new(x0 + cx, y, cw, 16);
                    let (a, b) = widget::choice(&mut d, r, "", &value, editable);
                    if editable {
                        t.push_choice(a, mk(i, -1), b, mk(i, 1));
                    }
                }
                if let Some(c) = s.colour.and_then(|c| rules.colours.get(c as usize)) {
                    d.fill(Rect::new(x0 + 432, y + 3, 10, 10), *c);
                    d.frame(Rect::new(x0 + 432, y + 3, 10, 10), colour::EDGE);
                }
            }
            y += 18;
        }
        y += 8;
        let half = 295;
        if dm {
            d.text_left(
                Rect::new(x0, y, 600, 16),
                &format!(
                    "{} credits each    /    Construction vehicle only    /    No income",
                    glasnost_sim::deathmatch::BUDGET
                ),
                colour::TEXT,
            );
        } else {
            choice(
                &mut d,
                &mut t,
                Rect::new(x0, y, half, 16),
                "Credits",
                &self.credits.to_string(),
                &SetupHit::Credits,
            );
            choice(
                &mut d,
                &mut t,
                Rect::new(x0 + 305, y, half, 16),
                "Units",
                &self.units.to_string(),
                &SetupHit::Units,
            );
        }
        y += 20;
        let speed = format!("{} of 7", self.speed + 1);
        choice(
            &mut d,
            &mut t,
            Rect::new(x0, y, half, 16),
            "Game speed",
            &speed,
            &SetupHit::Speed,
        );
        if list.is_some() {
            let toggle = Rect::new(x0 + 305, y, half, 16);
            widget::button(
                &mut d,
                toggle,
                if dm {
                    "Deathmatch  [ON]"
                } else {
                    "Deathmatch  [OFF]"
                },
                hot(toggle),
                true,
            );
            t.push(toggle, SetupHit::Deathmatch);
        }
        y += 24;
        if dm {
            for (i, text) in [
                "04:00   Build a base and train a ground army.",
                "01:00   Scout report. Double one line's speed.",
                "00:00   All buildings fall. Last army wins.",
                "Choose connected land starts. No sea crossings.",
            ]
            .into_iter()
            .enumerate()
            {
                let ink = if i == 3 { colour::ACCENT } else { colour::TEXT };
                d.text_left(Rect::new(x0, y + i as i32 * 17, 422, 16), text, ink);
            }
            y += 72;
        }
        // The original's yes/no settings, then our own fixes layer in the
        // grid's last place, and on the skirmish screen our own dummy mode
        // (#439) on a row of its own.
        let boxes = FLAGS
            .iter()
            .filter(|_| !dm)
            .map(|(f, name)| (self.flags[*f as usize], *name, SetupHit::Toggle(*f)))
            .chain([(self.fixes, PLAY_FIXES_NAME, SetupHit::Fixes)])
            .chain(
                list.filter(|_| !dm)
                    .map(|l| (l.dummy, DUMMY_NAME, SetupHit::Dummy)),
            );
        for (k, (on, name, hit)) in boxes.enumerate() {
            let r = Rect::new(x0 + (k as i32 % 3) * 200, y + (k as i32 / 3) * 20, 190, 16);
            let box_r = Rect::new(r.x, r.y + 2, 12, 12);
            d.fill(box_r, colour::RAISED);
            d.frame(box_r, if hot(r) { colour::ACCENT } else { colour::EDGE });
            if on {
                d.fill(box_r.inset(3), colour::ACCENT);
            }
            let ink = if game_wide { colour::TEXT } else { colour::DIM };
            d.text_left(
                Rect::new(r.x + 14, r.y, r.w - 14, 16),
                &crate::font::fit(name, r.w - 14),
                ink,
            );
            if game_wide {
                t.push(r, hit);
            }
        }
        if let Some(l) = list {
            // design: map picker (lead's request 2026-11-13): the chosen map's preview below the settings, which opens the picker
            let thumb = Rect::new(outer.right() - 170, outer.y + 300, 160, 100);
            let (shown, empty) = if matched {
                (l.shown, "No preview")
            } else {
                (Shown::NONE, "No map matches")
            };
            mappick::draw_preview(&mut d, thumb, &shown, empty);
            if hot(thumb) {
                d.frame(thumb, colour::ACCENT);
            }
            t.push_hit(thumb, SetupHit::OpenMaps);
        }
        let problem = self.effective(dm).problem(rules, maps);
        let by = outer.bottom() - 30;
        let note = match (room.and_then(|f| f.note.as_ref()), &problem) {
            (Some((text, bad)), _) => Some((text.clone(), *bad)),
            _ if !matched => Some(("No map matches the search and filters".to_owned(), true)),
            (None, Some(p)) => Some((p.to_string(), true)),
            (None, None) if room.is_none() && self.watching() => Some((
                "Observer mode     Wheel to zoom, 1-8 to follow a player".into(),
                false,
            )),
            (None, None) if room.is_none() => {
                Some(("To watch a match, change You to AI.".into(), false))
            }
            (None, None) => None,
        };
        let note_width = if room.is_some_and(|f| f.invite) {
            let invite = Rect::new(outer.right() - 350, by, 110, 20);
            widget::button_primary(&mut d, invite, "Invite player", hot(invite), true, 1);
            t.push(invite, SetupHit::Invite);
            248
        } else {
            360
        };
        if let Some((text, bad)) = note {
            footer_note(
                &mut d,
                Rect::new(x0, by, note_width, 20),
                room,
                &text,
                bad,
                false,
            );
        }
        let back = Rect::new(outer.right() - 230, by, 100, 20);
        let go = Rect::new(outer.right() - 120, by, 110, 20);
        let (back_label, go_label, go_on) = match room {
            None if self.watching() => ("Back", "Watch game", problem.is_none() && matched),
            None => ("Back", "Start game", problem.is_none() && matched),
            // The host starts a setup without a problem; the others say
            // ready or not.
            Some(f) => (
                "Leave",
                f.go.as_str(),
                f.go_enabled && (!f.host || problem.is_none()),
            ),
        };
        widget::button(&mut d, back, back_label, hot(back), true);
        widget::button(&mut d, go, go_label, hot(go), go_on);
        t.push(back, SetupHit::Back);
        if go_on {
            t.push(go, SetupHit::Start_);
        }
        (d, t)
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_compact(
        &self,
        size: (i32, i32),
        safe: SafeArea,
        rules: &SetupRules,
        maps: &[MapEntry],
        hover: Option<Point>,
        room: Option<&RoomFrame>,
        list: Option<&Listed<'_>>,
        scroll: i32,
    ) -> (DrawList, Targets<SetupHit>, ScrollMetrics, Option<Rect>) {
        let (w, h) = size;
        let mut d = DrawList::new();
        let mut t = Targets::new();
        d.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
        let outer = Rect::new(0, 0, w, h);
        let dm = list.is_some_and(|l| l.deathmatch);
        let title = if dm {
            "DEATHMATCH"
        } else {
            room.map_or("SKIRMISH SETUP", |r| r.title.as_str())
        };
        let vp_x = 1 + safe.left;
        let vp_w = (w - 2 - safe.left - safe.right).max(120);
        let wide = vp_w >= 540;
        let scale = DrawList::left_text_scale(vp_w, title);
        let header_bottom = widget::panel_safe(&mut d, outer, safe, Some(title), scale);
        let chat_typing = room.and_then(|r| r.chat.as_ref()).is_some_and(|c| c.typing);
        let footer_h = if chat_typing {
            safe.bottom
        } else {
            (if wide { 50 } else { 70 }) + safe.bottom
        };
        let viewport = Rect::new(
            vp_x,
            header_bottom,
            vp_w,
            (h - header_bottom - footer_h).max(40),
        );
        let bar_w = 6;
        let pad = 10;
        let inner_w = (viewport.w - pad * 2 - bar_w).max(120);
        let x0 = viewport.x + pad;
        let hot_in = |r: Rect| hover.is_some_and(|p| viewport.contains(p) && r.contains(p));
        let hot = |r: Rect| hover.is_some_and(|p| r.contains(p));
        let game_wide = room.is_none_or(|r| r.host);
        let matched = list.is_none_or(|l| l.any);
        let row_h = if wide { 34 } else { 38 };
        let cell_h = if wide { 30 } else { 36 };
        let cap_h = 11;
        let field_h = cell_h + cap_h;
        let gap = 6;

        // First measure total content height to clamp scroll accurately.
        let slot_count = rows(maps.get(self.map));
        let card_height = |s: &Slot| -> i32 {
            if s.kind == SlotKind::Closed {
                return row_h;
            }
            let inner_rows = if wide {
                2
            } else if s.kind == SlotKind::Ai && !dm {
                4
            } else {
                3
            };
            10 + inner_rows * field_h + (inner_rows - 1) * gap
        };
        let mut content_h = 8; // top padding
        let invite = room.is_some_and(|f| f.invite);
        if invite {
            content_h += 44 + gap;
        }
        if !self.mod_options.is_empty() {
            content_h += 44 + gap;
        }
        // Map section: label + choice + optional preview/buttons row
        content_h += 14 + row_h + gap;
        if list.is_some() {
            content_h += if wide { 76 } else { 80 } + gap;
        }
        // Players section
        content_h += 18;
        for s in self.slots.iter().take(slot_count) {
            content_h += card_height(s) + gap;
        }
        // Settings section
        content_h += 18;
        if dm {
            let dm_info = format!(
                "{} credits each / Construction vehicle only / No income",
                glasnost_sim::deathmatch::BUDGET
            );
            let mut dm_lines = font::wrap(&dm_info, inner_w).len() as i32;
            for line in [
                "04:00 Build a base and train a ground army.",
                "01:00 Scout report. Double one line's speed.",
                "00:00 All buildings fall. Last army wins.",
                "Choose connected land starts. No sea crossings.",
            ] {
                dm_lines += font::wrap(line, inner_w).len() as i32;
            }
            content_h += dm_lines * 13 + 6 + row_h + gap;
        } else if wide {
            // Credits + Units on row 1, Game speed on row 2
            content_h += 2 * (row_h + gap);
        } else {
            // Credits, Units, Game speed stacked
            content_h += 3 * (row_h + gap);
        }
        // Checkboxes
        let checkbox_items: Vec<(bool, &str, SetupHit)> = FLAGS
            .iter()
            .filter(|_| !dm)
            .map(|(f, name)| (self.flags[*f as usize], *name, SetupHit::Toggle(*f)))
            .chain([(self.fixes, PLAY_FIXES_NAME, SetupHit::Fixes)])
            .chain(
                list.filter(|_| !dm)
                    .map(|l| (l.dummy, DUMMY_NAME, SetupHit::Dummy)),
            )
            .collect();
        let cb_cols = if wide {
            3
        } else if inner_w >= 340 {
            2
        } else {
            1
        };
        if cb_cols == 1 {
            content_h += checkbox_items.len() as i32 * (row_h + gap);
        } else {
            let mut col = 0;
            for &(_, name, _) in &checkbox_items {
                let full = cb_cols == 2 && font::text_width(name) + 34 > (inner_w - gap) / 2;
                if full {
                    if col > 0 {
                        content_h += row_h + gap;
                        col = 0;
                    }
                    content_h += row_h + gap;
                } else {
                    if col == 0 {
                        content_h += row_h + gap;
                    }
                    col = (col + 1) % cb_cols;
                }
            }
        }
        // Optional inline room chat
        let has_chat = room.and_then(|r| r.chat.as_ref()).is_some();
        if has_chat {
            content_h += 120 + gap;
        }
        content_h += 8;

        let metrics = ScrollMetrics {
            viewport,
            content_h,
        };
        let scroll = metrics.clamp(scroll);

        let mut body = DrawList::new();
        let mut y = viewport.y + 8 - scroll;
        if invite {
            let button = Rect::new(x0, y, inner_w, 44);
            widget::button_primary(&mut body, button, "Invite player", hot_in(button), true, 1);
            t.push_scrolled(button, viewport, SetupHit::Invite);
            y += button.h + gap;
        }
        if !self.mod_options.is_empty() {
            let button = Rect::new(x0, y, inner_w, 44);
            widget::button(&mut body, button, "Mod options", hot_in(button), true);
            t.push_scrolled(button, viewport, SetupHit::ModOptions);
            y += button.h + gap;
        }

        // 1. Map section
        body.text_left(Rect::new(x0, y, inner_w, 12), "MAP", colour::ACCENT);
        y += 14;
        let map_label = match maps.get(self.map) {
            Some(m) if matched => format!("{} ({} starts)", m.label, m.starts),
            Some(_) => "(no map matches)".to_owned(),
            None => "(none)".to_owned(),
        };
        let map_r = Rect::new(x0, y, inner_w, row_h);
        let map_en = if list.is_some() { matched } else { game_wide };
        let (ma, mb) = widget::choice_touch(&mut body, map_r, "", &map_label, map_en, 1);
        if map_en {
            t.push_choice_scrolled(ma, SetupHit::Map(-1), mb, SetupHit::Map(1), viewport);
        }
        y += row_h + gap;

        if let Some(l) = list {
            let box_h = if wide { 76 } else { 80 };
            let thumb_w = (inner_w * 42 / 100).clamp(112, 160);
            let thumb = Rect::new(x0, y, thumb_w, box_h);
            let (shown, empty) = if matched {
                (l.shown, "No preview")
            } else {
                (Shown::NONE, "No map matches")
            };
            mappick::draw_preview(&mut body, thumb, &shown, empty);
            if hot_in(thumb) {
                body.frame(thumb, colour::ACCENT);
            }
            t.push_hit_clipped(thumb, viewport, SetupHit::OpenMaps);

            let rx = thumb.right() + 8;
            let rw = (x0 + inner_w - rx).max(80);
            let bh = (box_h - gap) / 2;
            let open = Rect::new(rx, y, rw, bh);
            widget::button_scaled(&mut body, open, "Choose map", hot_in(open), true, 1);
            t.push_scrolled(open, viewport, SetupHit::OpenMaps);

            let toggle = Rect::new(rx, y + bh + gap, rw, box_h - bh - gap);
            widget::button_quiet(
                &mut body,
                toggle,
                if dm {
                    "Deathmatch [ON]"
                } else {
                    "Deathmatch [OFF]"
                },
                hot_in(toggle),
                true,
            );
            if dm {
                body.frame(toggle, colour::ACCENT);
            }
            t.push_scrolled(toggle, viewport, SetupHit::Deathmatch);
            y += box_h + gap;
        }

        // 2. Players section (cards)
        y += 4;
        body.text_left(Rect::new(x0, y, inner_w, 12), "PLAYERS", colour::ACCENT);
        y += 14;

        for (i, s) in self.slots.iter().enumerate().take(slot_count) {
            let name = room.and_then(|r| r.names[i].as_deref());
            let kind = match s.kind {
                SlotKind::Human if room.is_some() => name.unwrap_or("Open"),
                SlotKind::Human => "You",
                SlotKind::Ai => "AI",
                SlotKind::Closed => "Closed",
            };
            let kind_editable = match room {
                None => true,
                Some(f) => f.host && name.is_none(),
            };
            if s.kind == SlotKind::Closed {
                let r = Rect::new(x0, y, inner_w, row_h);
                if kind_editable {
                    let (a, b) = widget::choice_touch(&mut body, r, "", kind, true, 1);
                    t.push_choice_scrolled(
                        a,
                        SetupHit::Kind(i, -1),
                        b,
                        SetupHit::Kind(i, 1),
                        viewport,
                    );
                } else {
                    body.fill(r, colour::PANEL);
                    body.frame(r, colour::EDGE);
                    body.text_centred(r, kind, colour::DIM);
                }
                y += row_h + gap;
                continue;
            }

            let ch = card_height(s);
            let card = Rect::new(x0, y, inner_w, ch);
            body.fill(card, colour::PANEL);
            body.frame(card, colour::EDGE);
            let swatch = s
                .colour
                .and_then(|c| rules.colours.get(c as usize))
                .copied();
            // Neutral slate stripe for Random so it is never mistaken for a chosen colour.
            let stripe_ink = swatch.unwrap_or(colour::EDGE);
            body.fill(
                Rect::new(card.x + 1, card.y + 1, 4, (card.h - 2).max(0)),
                stripe_ink,
            );

            let editable =
                room.is_none_or(|f| f.mine == Some(i) || (f.host && s.kind == SlotKind::Ai));
            let cx = card.x + 9;
            let cw = (card.w - 14).max(80);
            let mut cy = card.y + 4;

            let country = s
                .country
                .and_then(|c| rules.country_label(c))
                .unwrap_or("Random");
            let colour_label = match swatch {
                Some(rgb) => colour_name(rgb),
                None => "Random",
            };
            let team = s.team.map_or("None".to_owned(), |c| format!("Team {c}"));
            let start = s
                .start
                .map_or("Random".to_owned(), |c| format!("Start {}", c + 1));

            let push_cell = |body: &mut DrawList,
                             t: &mut Targets<SetupHit>,
                             r: Rect,
                             caption: &str,
                             val: &str,
                             en: bool,
                             mk: fn(usize, i32) -> SetupHit| {
                if !caption.is_empty() {
                    body.text_left(Rect::new(r.x, r.y, r.w, cap_h), caption, colour::DIM);
                }
                let pr = Rect::new(r.x, r.y + cap_h, r.w, (r.h - cap_h).max(16));
                let (a, b) = widget::choice_touch(body, pr, "", val, en, 1);
                if en {
                    t.push_choice_scrolled(a, mk(i, -1), b, mk(i, 1), viewport);
                }
            };
            let push_colour = |body: &mut DrawList, t: &mut Targets<SetupHit>, r: Rect| {
                body.text_left(Rect::new(r.x, r.y, r.w, cap_h), "Colour", colour::DIM);
                let pr = Rect::new(r.x, r.y + cap_h, r.w, (r.h - cap_h).max(16));
                let (a, b) =
                    widget::choice_swatch_touch(body, pr, colour_label, swatch, editable, 1);
                if editable {
                    t.push_choice_scrolled(
                        a,
                        SetupHit::Colour(i, -1),
                        b,
                        SetupHit::Colour(i, 1),
                        viewport,
                    );
                }
            };

            if wide {
                // Row 1: Player | Country | Colour (+ room mark)
                let w1 = (cw - 2 * gap) / 3;
                let r_kind = Rect::new(cx, cy, w1, field_h);
                if kind_editable {
                    push_cell(
                        &mut body,
                        &mut t,
                        r_kind,
                        "Player",
                        kind,
                        true,
                        SetupHit::Kind,
                    );
                } else {
                    body.text_left(
                        Rect::new(r_kind.x, r_kind.y, r_kind.w, cap_h),
                        "Player",
                        colour::DIM,
                    );
                    let pr = Rect::new(r_kind.x, r_kind.y + cap_h, r_kind.w, cell_h);
                    let mine = room.is_none_or(|f| f.mine == Some(i));
                    let ink = if mine { colour::ACCENT } else { colour::TEXT };
                    body.fill(pr, colour::RAISED);
                    body.frame(pr, colour::EDGE);
                    let label = if let Some(f) = room {
                        let mark = if f.host_row == Some(i) {
                            " (Host)"
                        } else if f.ready[i] {
                            " (Ready)"
                        } else {
                            ""
                        };
                        format!("{kind}{mark}")
                    } else {
                        kind.to_owned()
                    };
                    body.text_left(pr, &label, ink);
                }
                let r_country = Rect::new(cx + w1 + gap, cy, w1, field_h);
                push_cell(
                    &mut body,
                    &mut t,
                    r_country,
                    "Country",
                    country,
                    editable,
                    SetupHit::Country,
                );
                let r_colour = Rect::new(cx + 2 * (w1 + gap), cy, cw - 2 * (w1 + gap), field_h);
                push_colour(&mut body, &mut t, r_colour);
                cy += field_h + gap;

                // Row 2: Team | Start | Script | Difficulty
                if dm {
                    let half = (cw - gap) / 2;
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx, cy, half, field_h),
                        "Start",
                        &start,
                        editable,
                        SetupHit::Start,
                    );
                    if s.kind == SlotKind::Ai {
                        body.text_centred(
                            Rect::new(cx + half + gap, cy + cap_h, cw - half - gap, cell_h),
                            "Deathmatch",
                            colour::ACCENT,
                        );
                    }
                } else if s.kind == SlotKind::Ai {
                    let w4 = (cw - 3 * gap) / 4;
                    let script = script_label(s.ai.script, rules, room);
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx, cy, w4, field_h),
                        "Team",
                        &team,
                        editable,
                        SetupHit::Team,
                    );
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx + w4 + gap, cy, w4, field_h),
                        "Start",
                        &start,
                        editable,
                        SetupHit::Start,
                    );
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx + 2 * (w4 + gap), cy, w4, field_h),
                        "Script",
                        script,
                        editable,
                        SetupHit::Script,
                    );
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx + 3 * (w4 + gap), cy, cw - 3 * (w4 + gap), field_h),
                        "Difficulty",
                        s.ai.difficulty.name(),
                        editable,
                        SetupHit::Difficulty,
                    );
                } else {
                    let half = (cw - gap) / 2;
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx, cy, half, field_h),
                        "Team",
                        &team,
                        editable,
                        SetupHit::Team,
                    );
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx + half + gap, cy, cw - half - gap, field_h),
                        "Start",
                        &start,
                        editable,
                        SetupHit::Start,
                    );
                }
            } else {
                // Portrait compact card
                let half = (cw - gap) / 2;
                let right_w = cw - half - gap;
                // Row 1: Player kind (or member name + ready mark) | Colour
                let r_kind = Rect::new(cx, cy, half, field_h);
                if kind_editable {
                    push_cell(
                        &mut body,
                        &mut t,
                        r_kind,
                        "Player",
                        kind,
                        true,
                        SetupHit::Kind,
                    );
                } else {
                    body.text_left(
                        Rect::new(r_kind.x, r_kind.y, r_kind.w, cap_h),
                        "Player",
                        colour::DIM,
                    );
                    let pr = Rect::new(r_kind.x, r_kind.y + cap_h, r_kind.w, cell_h);
                    let mine = room.is_none_or(|f| f.mine == Some(i));
                    let ink = if mine { colour::ACCENT } else { colour::TEXT };
                    body.fill(pr, colour::RAISED);
                    body.frame(pr, colour::EDGE);
                    let badge = room.map(|f| {
                        if f.host_row == Some(i) {
                            ("Host", colour::ACCENT)
                        } else if f.ready[i] {
                            ("Ready", colour::GOOD)
                        } else if name.is_some() {
                            ("Wait", colour::DIM)
                        } else {
                            ("", colour::DIM)
                        }
                    });
                    if let Some((mark, mink)) = badge.filter(|(m, _)| !m.is_empty()) {
                        let mw = font::text_width(mark) + 8;
                        body.text_left(
                            Rect::new(pr.x + 2, pr.y, (pr.w - mw - 2).max(0), pr.h),
                            kind,
                            ink,
                        );
                        body.text_centred(Rect::new(pr.right() - mw, pr.y, mw, pr.h), mark, mink);
                    } else {
                        body.text_left(pr, kind, ink);
                    }
                }
                let r_colour = Rect::new(cx + half + gap, cy, right_w, field_h);
                push_colour(&mut body, &mut t, r_colour);
                cy += field_h + gap;

                // Row 2: Country | Team (or full-width Country in Deathmatch)
                if dm {
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx, cy, cw, field_h),
                        "Country",
                        country,
                        editable,
                        SetupHit::Country,
                    );
                } else {
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx, cy, half, field_h),
                        "Country",
                        country,
                        editable,
                        SetupHit::Country,
                    );
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx + half + gap, cy, right_w, field_h),
                        "Team",
                        &team,
                        editable,
                        SetupHit::Team,
                    );
                }
                cy += field_h + gap;

                // Row 3 (and Row 4 for standard AI): Start | Script / Difficulty
                if s.kind == SlotKind::Ai && !dm {
                    let script = script_label(s.ai.script, rules, room);
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx, cy, half, field_h),
                        "Start",
                        &start,
                        editable,
                        SetupHit::Start,
                    );
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx + half + gap, cy, right_w, field_h),
                        "Script",
                        script,
                        editable,
                        SetupHit::Script,
                    );
                    cy += field_h + gap;
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx, cy, cw, field_h),
                        "Difficulty",
                        s.ai.difficulty.name(),
                        editable,
                        SetupHit::Difficulty,
                    );
                } else if s.kind == SlotKind::Ai && dm {
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx, cy, half, field_h),
                        "Start",
                        &start,
                        editable,
                        SetupHit::Start,
                    );
                    body.text_centred(
                        Rect::new(cx + half + gap, cy + cap_h, right_w, cell_h),
                        "Deathmatch",
                        colour::ACCENT,
                    );
                } else {
                    push_cell(
                        &mut body,
                        &mut t,
                        Rect::new(cx, cy, cw, field_h),
                        "Start",
                        &start,
                        editable,
                        SetupHit::Start,
                    );
                }
            }
            y += ch + gap;
        }

        // 3. Game settings section
        y += 4;
        body.text_left(Rect::new(x0, y, inner_w, 12), "SETTINGS", colour::ACCENT);
        y += 14;
        let speed = format!("{} of 7", self.speed + 1);
        let push_setting = |body: &mut DrawList,
                            t: &mut Targets<SetupHit>,
                            r: Rect,
                            label: &str,
                            value: &str,
                            mk: fn(i32) -> SetupHit| {
            let (a, b) = widget::choice_touch(body, r, label, value, game_wide, 1);
            if game_wide {
                t.push_choice_scrolled(a, mk(-1), b, mk(1), viewport);
            }
        };
        if dm {
            let dm_info = format!(
                "{} credits each / Construction vehicle only / No income",
                glasnost_sim::deathmatch::BUDGET
            );
            for line in font::wrap(&dm_info, inner_w) {
                body.text_left(Rect::new(x0, y, inner_w, 12), &line, colour::TEXT);
                y += 13;
            }
            for (idx, text) in [
                "04:00 Build a base and train a ground army.",
                "01:00 Scout report. Double one line's speed.",
                "00:00 All buildings fall. Last army wins.",
                "Choose connected land starts. No sea crossings.",
            ]
            .into_iter()
            .enumerate()
            {
                let ink = if idx == 3 {
                    colour::ACCENT
                } else {
                    colour::TEXT
                };
                for line in font::wrap(text, inner_w) {
                    body.text_left(Rect::new(x0, y, inner_w, 12), &line, ink);
                    y += 13;
                }
            }
            y += 6;
            push_setting(
                &mut body,
                &mut t,
                Rect::new(x0, y, inner_w, row_h),
                "Game speed",
                &speed,
                SetupHit::Speed,
            );
            y += row_h + gap;
        } else if wide {
            let half = (inner_w - gap) / 2;
            push_setting(
                &mut body,
                &mut t,
                Rect::new(x0, y, half, row_h),
                "Credits",
                &self.credits.to_string(),
                SetupHit::Credits,
            );
            push_setting(
                &mut body,
                &mut t,
                Rect::new(x0 + half + gap, y, inner_w - half - gap, row_h),
                "Units",
                &self.units.to_string(),
                SetupHit::Units,
            );
            y += row_h + gap;
            push_setting(
                &mut body,
                &mut t,
                Rect::new(x0, y, half, row_h),
                "Game speed",
                &speed,
                SetupHit::Speed,
            );
            y += row_h + gap;
        } else {
            push_setting(
                &mut body,
                &mut t,
                Rect::new(x0, y, inner_w, row_h),
                "Credits",
                &self.credits.to_string(),
                SetupHit::Credits,
            );
            y += row_h + gap;
            push_setting(
                &mut body,
                &mut t,
                Rect::new(x0, y, inner_w, row_h),
                "Units",
                &self.units.to_string(),
                SetupHit::Units,
            );
            y += row_h + gap;
            push_setting(
                &mut body,
                &mut t,
                Rect::new(x0, y, inner_w, row_h),
                "Game speed",
                &speed,
                SetupHit::Speed,
            );
            y += row_h + gap;
        }

        // Checkboxes
        let mut col = 0;
        let col_w = (inner_w - (cb_cols - 1) * gap) / cb_cols;
        for (on, name, hit) in checkbox_items {
            let full = cb_cols == 1 || (cb_cols == 2 && font::text_width(name) + 34 > col_w);
            let r = if full {
                if col > 0 {
                    y += row_h + gap;
                    col = 0;
                }
                let r = Rect::new(x0, y, inner_w, row_h);
                y += row_h + gap;
                r
            } else {
                let rx = x0 + col * (col_w + gap);
                let rw = if col == cb_cols - 1 {
                    x0 + inner_w - rx
                } else {
                    col_w
                };
                let r = Rect::new(rx, y, rw, row_h);
                col += 1;
                if col >= cb_cols {
                    col = 0;
                    y += row_h + gap;
                }
                r
            };
            widget::checkbox_touch(&mut body, r, name, on, hot_in(r), game_wide, 1);
            if game_wide {
                t.push_scrolled(r, viewport, hit);
            }
        }
        if col > 0 {
            y += row_h + gap;
        }

        // Optional inline room chat
        let mut chat_field = None;
        if let Some(chat) = room.and_then(|r| r.chat.as_ref()) {
            let chat_r = Rect::new(x0, y, inner_w, 114);
            let field = crate::chat::view(&mut body, chat_r, &chat.lines, &chat.input, chat.typing);
            let vis = field.intersect(&viewport);
            if !vis.is_empty() {
                chat_field = Some(vis);
            }
        }

        d.clipped(viewport, body);
        widget::scroll_fades(&mut d, metrics, scroll);
        widget::scrollbar(
            &mut d,
            Rect::new(
                viewport.right() - bar_w,
                viewport.y + 2,
                bar_w,
                (viewport.h - 4).max(0),
            ),
            scroll,
            viewport.h,
            content_h,
        );

        // 4. Sticky bottom bar (hidden while room chat keyboard toolbar is active)
        if !chat_typing {
            let footer = Rect::new(
                1,
                viewport.bottom(),
                (w - 2).max(0),
                (h - viewport.bottom() - 1).max(0),
            );
            d.fill(footer, colour::PANEL);
            d.fill(Rect::new(footer.x, footer.y, footer.w, 1), colour::ACCENT);

            let problem = self.effective(dm).problem(rules, maps);
            let note = match (room.and_then(|f| f.note.as_ref()), &problem) {
                (Some((text, bad)), _) => Some((text.clone(), *bad)),
                _ if !matched => Some(("No map matches the search and filters".to_owned(), true)),
                (None, Some(p)) => Some((p.to_string(), true)),
                (None, None) if room.is_none() && self.watching() => Some((
                    "Observer mode: pinch to zoom, tap a player to follow".into(),
                    false,
                )),
                (None, None) if room.is_none() => {
                    Some(("To watch a match, change You to AI.".into(), false))
                }
                (None, None) => None,
            };
            let (back_label, go_label, go_on) = match room {
                None if self.watching() => ("Back", "Watch game", problem.is_none() && matched),
                None => ("Back", "Start game", problem.is_none() && matched),
                Some(f) => (
                    "Leave",
                    f.go.as_str(),
                    f.go_enabled && (!f.host || problem.is_none()),
                ),
            };

            let foot_left = viewport.x + 10;
            let foot_right = viewport.right() - 10;
            let foot_usable_h = (footer.h - safe.bottom).max(40);
            let (back, go) = if wide {
                let go_w = 160;
                let back_w = 92;
                let bh = 38.min((foot_usable_h - 8).max(32));
                let by = footer.y + (foot_usable_h - bh) / 2;
                let go = Rect::new(foot_right - go_w, by, go_w, bh);
                let back = Rect::new(go.x - 8 - back_w, by, back_w, bh);
                if let Some((text, bad)) = note {
                    let nw = (back.x - foot_left - 8).max(0);
                    footer_note(
                        &mut d,
                        Rect::new(foot_left, by, nw, bh),
                        room,
                        &text,
                        bad,
                        false,
                    );
                }
                (back, go)
            } else {
                let double = room.is_some_and(|f| f.option_warning.is_some());
                if let Some((text, bad)) = note {
                    let nw = (foot_right - foot_left).max(0);
                    let r = if double {
                        Rect::new(foot_left, footer.y + 2, nw, 2 * font::LINE_HEIGHT)
                    } else {
                        Rect::new(foot_left, footer.y + 4, nw, 14)
                    };
                    footer_note(&mut d, r, room, &text, bad, true);
                }
                let by = footer.y + if double { 26 } else { 21 };
                let bh = (footer.y + foot_usable_h - by - 5).clamp(38, 44);
                let fw = (foot_right - foot_left).max(160);
                let back_w = (fw * 32 / 100).clamp(76, 118);
                let go_w = fw - back_w - 8;
                (
                    Rect::new(foot_left, by, back_w, bh),
                    Rect::new(foot_left + back_w + 8, by, go_w, bh),
                )
            };
            let go_scale = if go.w >= 140 && go.h >= 34 { 2 } else { 1 };
            widget::button_quiet(&mut d, back, back_label, hot(back), true);
            widget::button_primary(&mut d, go, go_label, hot(go), go_on, go_scale);
            t.push(back, SetupHit::Back);
            if go_on {
                t.push(go, SetupHit::Start_);
            }
        }
        (d, t, metrics, chat_field)
    }
}

/// Classifies an arbitrary RGBA house swatch into a readable human colour name
/// (works for both standard and colour-blind palettes).
fn colour_name([r, g, b, _]: [u8; 4]) -> &'static str {
    let (ri, gi, bi) = (i32::from(r), i32::from(g), i32::from(b));
    let max = ri.max(gi).max(bi);
    let min = ri.min(gi).min(bi);
    let delta = max - min;
    if max < 48 {
        return "Black";
    }
    if delta < 28 {
        return if max > 200 { "White" } else { "Grey" };
    }
    // Hue in [0, 360) using integer arithmetic.
    let hue = if max == ri {
        ((gi - bi) * 60 / delta).rem_euclid(360)
    } else if max == gi {
        120 + (bi - ri) * 60 / delta
    } else {
        240 + (ri - gi) * 60 / delta
    };
    match hue {
        0..=14 | 346..=359 => {
            if min > 120 {
                "Pink"
            } else {
                "Red"
            }
        }
        15..=37 => "Orange",
        38..=54 => "Gold",
        55..=74 => "Yellow",
        75..=154 => "Green",
        155..=184 => "Teal",
        185..=205 => "Cyan",
        206..=255 => "Blue",
        256..=295 => "Purple",
        296..=345 => {
            if min > 110 {
                "Pink"
            } else {
                "Magenta"
            }
        }
        _ => "Amber",
    }
}

/// Chat rendered inside a compact network room view.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomChat {
    /// Chat log lines, oldest first.
    pub lines: Vec<crate::chat::Line>,
    /// The line being typed.
    pub input: String,
    /// Whether the chat field is focused.
    pub typing: bool,
}

/// How the setup screen shows a network room (our own layout): the
/// client fills it from the relay's view of the room.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomFrame {
    /// The panel's title (the room code).
    pub title: String,
    /// Lua seats use the shared mod's strategy.
    pub mod_ai: bool,
    /// The name of the member on each person's row; `None` while open.
    pub names: [Option<String>; MAX_SLOTS],
    /// Each row's member's ready mark.
    pub ready: [bool; MAX_SLOTS],
    /// The host's row.
    pub host_row: Option<usize>,
    /// This member's row.
    pub mine: Option<usize>,
    /// Whether this member is the host.
    pub host: bool,
    /// The browser host can open the invitation dialog.
    pub invite: bool,
    /// The go button's label ("Start game", "Ready", "Not ready").
    pub go: String,
    /// Whether the go button may be pressed.
    pub go_enabled: bool,
    /// A line in place of the setup's problem: a refusal, a missing map,
    /// what the room waits for; and whether it is bad.
    pub note: Option<(String, bool)>,
    /// Local feedback that must remain visible alongside a relay message.
    pub option_warning: Option<&'static str>,
    /// Chat shown inside a compact room view (ignored on desktop).
    pub chat: Option<RoomChat>,
}

fn footer_note(
    d: &mut DrawList,
    r: Rect,
    room: Option<&RoomFrame>,
    text: &str,
    bad: bool,
    centred: bool,
) {
    let draw = if centred {
        DrawList::text_centred
    } else {
        DrawList::text_left
    };
    let ink = if bad { colour::BAD } else { colour::TEXT };
    if let Some(warning) = room.and_then(|f| f.option_warning) {
        let line = font::LINE_HEIGHT;
        let mid = r.y + r.h / 2;
        draw(d, Rect::new(r.x, mid - line, r.w, line), text, ink);
        draw(d, Rect::new(r.x, mid, r.w, line), warning, colour::BAD);
    } else {
        draw(d, r, text, ink);
    }
}

fn offered_scripts(rules: &SetupRules) -> impl Iterator<Item = u8> + '_ {
    let mod_count = rules.mod_ais.len().min(scripts::MAX_MOD_AIS);
    REGISTRY
        .iter()
        .map(|e| e.id)
        .chain((0..mod_count).map(|i| scripts::MOD_ID_BASE + i as u8))
}

fn script_label<'a>(id: u8, rules: &'a SetupRules, room: Option<&RoomFrame>) -> &'a str {
    if let Some(idx) = scripts::mod_ai_index(id)
        && let Some(name) = rules.mod_ais.get(idx)
    {
        return name.as_str();
    }
    if id == glasnost_ai::lua::ID && room.is_some_and(|r| r.mod_ai) {
        "Mod Lua"
    } else {
        scripts::entry(id).map_or("Default", |e| e.name)
    }
}

/// What the skirmish screen shows of the map picker ([`Setup::view_listed`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Listed<'a> {
    /// Whether any map passes the picker's search and filters.
    pub any: bool,
    /// The chosen map's preview.
    pub shown: Shown<'a>,
    /// Whether our own *Dummy mode* (#439) is on: the shell's
    /// ([`crate::shell::Shell::dummy`]), shown in the settings' grid.
    pub dummy: bool,
    /// Local skirmish rules selected in the shell.
    pub deathmatch: bool,
}

/// A column of a player row: offset, width, value and target maker.
type Cell = (i32, i32, String, fn(usize, i32) -> SetupHit);

/// A target of the setup screen. Steps are usually −1 or +1.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SetupHit {
    /// Inspect or edit the active packages' match options.
    ModOptions,
    /// Return from the options panel.
    OptionsDone,
    /// Declaration index and signed step count. Zero resets to the default.
    OptionEdit(usize, i32),
    /// Select a member to move in a saved room, or cancel the selection.
    Assign(usize),
    /// Change which player operates an army in a saved room.
    Seat(usize, usize),
    /// Explicitly allow a vacant army to stay idle, or wait for it again.
    Idle(usize, bool),
    /// Open the browser host's invitation dialog.
    Invite,
    /// The map choice.
    Map(i32),
    /// Who plays slot `.0`.
    Kind(usize, i32),
    /// Slot `.0`'s country.
    Country(usize, i32),
    /// Slot `.0`'s colour.
    Colour(usize, i32),
    /// Slot `.0`'s team.
    Team(usize, i32),
    /// Slot `.0`'s start position.
    Start(usize, i32),
    /// A computer slot `.0`'s script (our own AI, #449).
    Script(usize, i32),
    /// A computer slot `.0`'s difficulty (our own AI, #449).
    Difficulty(usize, i32),
    /// The credits setting.
    Credits(i32),
    /// The unit-count setting.
    Units(i32),
    /// A yes/no setting.
    Toggle(Flag),
    /// Our own *Pathing and other fixes* (M8 step C7).
    Fixes,
    /// Our own *Dummy mode* (#439; skirmish only).
    Dummy,
    /// Switch between standard and Deathmatch rules.
    Deathmatch,
    /// The speed control.
    Speed(i32),
    /// Back to the main menu.
    Back,
    /// Start the game.
    Start_,
    /// Open the map picker (design: map picker (lead's request
    /// 2026-11-13); skirmish only).
    OpenMaps,
    /// Choose map `.0`, an index into the maps offered, in the picker.
    PickMap(usize),
    /// Type into the picker's search.
    SearchField,
    /// Empty the picker's search.
    ClearSearch,
    /// Step one of the picker's filters, or its sort.
    Filter(FilterKind, i32),
    /// Scroll the picker's list by rows.
    ScrollMaps(i32),
    /// Open or operate the local Lua map generator.
    Generate(crate::mapgen::GenHit),
    /// Close the picker.
    MapsDone,
}

/// Builds the game setup of a lobby (S-0412): [`setup::skirmish`], the
/// lobby's bases and speed values, the random choices resolved from the
/// lobby's own stream (claims 6 and 7) and the checks of claims 11 and 13.
pub fn game_setup(
    lobby: &Lobby,
    rules: &SimRules,
    offered: &[String],
    seed: u32,
    lobby_seed: u32,
) -> Result<GameSetup, setup::SetupError> {
    let mut g = setup::skirmish(
        rules,
        &lobby.players,
        lobby.settings.clone(),
        lobby.unit_count,
        seed,
    );
    // spec: S-0412 claim 1 (the bases setting and game speed are setup values)
    g.bases = lobby.bases;
    // spec: S-0201 claim 7 (the lobby's index replaces the game speed at skirmish start)
    g.game_speed = lobby.game_speed;
    // spec: S-0412 claims 6 and 7 (random country and colour, from the lobby's own stream)
    setup::resolve_lobby(&mut g, rules, &lobby.choices, offered, lobby_seed)?;
    if matches!(
        g.skirmish.mode,
        glasnost_sim::deathmatch::Mode::Deathmatch(_)
    ) {
        glasnost_sim::deathmatch::configure(&mut g);
        setup::check(&g, rules)?;
        return Ok(g);
    }
    setup::check(&g, rules)?;
    // design: #439 (the lobby's dummy mode is the setup's; a network game's lobby never has it)
    g.dummy = lobby.dummy;
    // design: own AI (#449): the AI choices by house; with every house on the default script at normal none are written, so such a setup is the one made before the choices existed
    if lobby.ai.iter().any(|s| !s.is_default()) {
        g.ai = lobby.ai.clone();
    }
    Ok(g)
}

#[cfg(test)]
mod tests {
    use super::*;

    // spec: S-0201 Formulas F5 table and claim 17 (a network game's period ⌊1000 / cap(s)⌋: 16, 22, 33, 50, 66, 83 and 100 ms for indices 0 to 6, against the single-player 8 and 16 × s)
    #[test]
    fn network_pacing_follows_the_cap_table() {
        let net: Vec<i64> = (0..=6).map(net_period_ms).collect();
        assert_eq!(net, [16, 22, 33, 50, 66, 83, 100]);
        let single: Vec<i64> = (0..=6).map(period_ms).collect();
        assert_eq!(single, [8, 16, 32, 48, 64, 80, 96]);
        assert_eq!(net_period_ms(9), 100, "out of range: the slowest");
    }

    fn rules() -> SetupRules {
        SetupRules {
            money: 1200,
            money_range: (1000, 3000, 100),
            units: 3,
            units_range: (1, 5),
            bases: true,
            flags: [false, true, true, true, true],
            game_speed: 4,
            countries: vec!["Alphaland".into(), "Betaland".into()],
            country_names: Vec::new(),
            mod_ais: Vec::new(),
            colours: vec![[200, 0, 0, 255]; 8],
        }
    }

    fn maps() -> Vec<MapEntry> {
        vec![
            MapEntry {
                label: "map A".into(),
                starts: 2,
            },
            MapEntry {
                label: "map B".into(),
                starts: 4,
            },
        ]
    }

    #[test]
    fn first_state_takes_the_rules_defaults() {
        // spec: S-0412 claim 1 (defaults offered come from the rules)
        let s = Setup::new(&rules());
        assert_eq!(s.credits, 1200);
        assert_eq!(s.units, 3);
        assert_eq!(s.flags, [false, true, true, true, true]);
        // spec: S-0201 claim 7 (the control starts at the lobby default index)
        assert_eq!(s.game_speed(), 4);
        assert_eq!(s.speed, 2);
        assert_eq!(s.players().count(), 2);
        assert_eq!(s.problem(&rules(), &maps()), None);
    }

    /// Our own fixes layer (M8 step C7): on in a new setup, toggled by its
    /// box, and carried into the lobby values as the game's layers.
    #[test]
    fn the_fixes_start_on_toggle_and_reach_the_lobby() {
        let r = rules();
        let mut s = Setup::new(&r);
        assert!(s.fixes, "on by default (docs/m8-plan.md)");
        assert_eq!(s.lobby(&r, &maps()).unwrap().layers, Layers::PLAY_FIXES);
        s.apply(&SetupHit::Fixes, &r, &maps());
        assert!(!s.fixes);
        assert_eq!(s.lobby(&r, &maps()).unwrap().layers, Layers::REFERENCE);
        assert_eq!(s.flags, r.flags, "the original's settings are untouched");
    }

    /// Our own AI's choices (#449): a computer row has a script and a
    /// difficulty selector, a person's row none; the choice reaches the
    /// lobby values and the game setup, and the default writes nothing.
    #[test]
    fn a_computer_row_chooses_its_script_and_difficulty() {
        let r = rules();
        let mut s = Setup::new(&r);
        let (_, t) = s.view((640, 480), &r, &maps(), None);
        assert!(t.rect_of(&SetupHit::Difficulty(1, 1)).is_some());
        assert!(t.rect_of(&SetupHit::Script(1, 1)).is_some());
        assert!(
            t.rect_of(&SetupHit::Difficulty(0, 1)).is_none(),
            "the person's row"
        );
        assert_eq!(s.slots[1].ai, AiSeat::DEFAULT);
        let rules_sim = glasnost_ai::fixture::rules();
        let offered = vec!["Alphaland".to_owned(), "Betaland".to_owned()];
        let lobby = s.lobby(&r, &maps()).unwrap();
        assert_eq!(lobby.ai, vec![AiSeat::DEFAULT; 2]);
        let g = game_setup(&lobby, &rules_sim, &offered, 1, 2).unwrap();
        assert!(g.ai.is_empty(), "the default writes no choice");
        let person = lobby.players.iter().position(|p| !p.ai).unwrap();
        let computer = lobby.players.iter().position(|p| p.ai).unwrap();
        // Every registered script can reach the game at Normal without
        // touching the difficulty selector or changing the person's seat.
        for entry in REGISTRY.iter().skip(1) {
            s.apply(&SetupHit::Script(1, 1), &r, &maps());
            let choice = AiSeat {
                script: entry.id,
                difficulty: AiDifficulty::Normal,
            };
            assert_eq!(s.slots[1].ai, choice, "{}", entry.name);
            let lobby = s.lobby(&r, &maps()).unwrap();
            let g = game_setup(&lobby, &rules_sim, &offered, 1, 2).unwrap();
            assert_eq!(g.ai_seat(computer), choice, "{}", entry.name);
            assert_eq!(g.ai_seat(person), AiSeat::DEFAULT);
        }
        s.apply(&SetupHit::Script(1, 1), &r, &maps());
        assert_eq!(s.slots[1].ai, AiSeat::DEFAULT, "round");
        s.apply(&SetupHit::Difficulty(1, 1), &r, &maps());
        assert_eq!(s.slots[1].ai.difficulty, AiDifficulty::Hard);
        s.apply(&SetupHit::Difficulty(1, 1), &r, &maps());
        assert_eq!(s.slots[1].ai.difficulty, AiDifficulty::Easy, "round");
        let lobby = s.lobby(&r, &maps()).unwrap();
        let easy = AiSeat {
            script: AiSeat::DEFAULT_SCRIPT,
            difficulty: AiDifficulty::Easy,
        };
        assert_eq!(lobby.ai[computer], easy);
        assert_eq!(lobby.ai[person], AiSeat::DEFAULT);
        let g = game_setup(&lobby, &rules_sim, &offered, 1, 2).unwrap();
        assert_eq!(g.ai_seat(computer), easy);
        assert_eq!(g.ai_seat(person), AiSeat::DEFAULT);
        // A computer above the person and a closed row between: the
        // choices follow the houses, whose order is not the rows' (S-0009
        // claim 19), and a closed row shifts nothing.
        let mut s = Setup::new(&r);
        s.apply(&SetupHit::Map(1), &r, &maps());
        s.slots[0].kind = SlotKind::Ai;
        s.slots[1].kind = SlotKind::Closed;
        s.slots[2].kind = SlotKind::Human;
        s.slots[3].kind = SlotKind::Ai;
        s.apply(&SetupHit::Difficulty(0, 1), &r, &maps());
        s.apply(&SetupHit::Difficulty(3, -1), &r, &maps());
        assert_eq!(s.house_order(), vec![2, 0, 3]);
        let hard = AiSeat {
            script: AiSeat::DEFAULT_SCRIPT,
            difficulty: AiDifficulty::Hard,
        };
        let lobby = s.lobby(&r, &maps()).unwrap();
        let g = game_setup(&lobby, &rules_sim, &offered, 1, 2).unwrap();
        let ai: Vec<bool> = g.houses.iter().take(3).map(|h| h.ai).collect();
        assert_eq!(ai, [false, true, true]);
        assert_eq!(g.ai_seat(0), AiSeat::DEFAULT, "the person");
        assert_eq!(g.ai_seat(1), hard, "row 0's computer");
        assert_eq!(g.ai_seat(2), easy, "row 3's computer");
    }

    #[test]
    fn speed_positions_map_to_indices_six_to_zero() {
        // spec: S-0201 claim 7 (positions slowest to fastest set indices 6, 5, …, 0)
        let mut s = Setup::new(&rules());
        for p in 0..=6u8 {
            s.speed = p;
            assert_eq!(s.game_speed(), 6 - p);
        }
        s.apply(&SetupHit::Speed(5), &rules(), &maps());
        assert_eq!(s.speed, 6);
    }

    #[test]
    fn sliders_step_and_clamp() {
        let r = rules();
        let mut s = Setup::new(&r);
        s.apply(&SetupHit::Credits(1), &r, &maps());
        assert_eq!(s.credits, 1300);
        for _ in 0..100 {
            s.apply(&SetupHit::Credits(1), &r, &maps());
        }
        assert_eq!(s.credits, 3000);
        s.apply(&SetupHit::Units(-1), &r, &maps());
        s.apply(&SetupHit::Units(-1), &r, &maps());
        s.apply(&SetupHit::Units(-1), &r, &maps());
        assert_eq!(s.units, 1);
    }

    #[test]
    fn random_states_cycle_with_the_values() {
        let r = rules();
        let mut s = Setup::new(&r);
        s.apply(&SetupHit::Country(1, 1), &r, &maps());
        assert_eq!(s.slots[1].country, Some(0));
        s.apply(&SetupHit::Country(1, 1), &r, &maps());
        s.apply(&SetupHit::Country(1, 1), &r, &maps());
        assert_eq!(s.slots[1].country, None);
        s.apply(&SetupHit::Colour(0, -1), &r, &maps());
        assert_eq!(s.slots[0].colour, Some(7));
        s.apply(&SetupHit::Team(0, 1), &r, &maps());
        assert_eq!(s.slots[0].team, Some(1));
        s.apply(&SetupHit::Start(0, -1), &r, &maps());
        assert_eq!(s.slots[0].start, Some(1));
        // The first row is the person's or a computer's, never closed.
        s.apply(&SetupHit::Kind(0, 1), &r, &maps());
        assert_eq!(s.slots[0].kind, SlotKind::Ai);
        s.apply(&SetupHit::Kind(0, -1), &r, &maps());
        assert_eq!(s.slots[0].kind, SlotKind::Human);
        s.apply(&SetupHit::Kind(2, 1), &r, &maps());
        assert_eq!(s.slots[2].kind, SlotKind::Ai);
    }

    /// The setup of a watch game: the first row a computer's too.
    fn watch_setup(r: &SetupRules) -> Setup {
        let mut s = Setup::new(r);
        s.apply(&SetupHit::Kind(0, 1), r, &maps());
        s
    }

    // design: watch mode (lead request 2026-11-02, an extra not in the original): with the first row a computer's and no person's row, the setup starts a watch game
    #[test]
    fn the_first_row_can_be_a_computer_for_a_watch_game() {
        let r = rules();
        let s = Setup::new(&r);
        assert!(!s.watching());
        let s = watch_setup(&r);
        assert_eq!(s.slots[0].kind, SlotKind::Ai);
        assert!(s.watching());
        assert_eq!(s.problem(&r, &maps()), None);
        // The skirmish view offers the first row's kind control.
        let (_, t) = s.view((800, 600), &r, &maps(), None);
        assert!(t.rect_of(&SetupHit::Kind(0, 1)).is_some());
        // Closing every row leaves no player and no watch game.
        let mut none = s.clone();
        for slot in &mut none.slots {
            slot.kind = SlotKind::Closed;
        }
        assert!(!none.watching());
        assert_eq!(none.problem(&r, &maps()), Some(Problem::TooFewPlayers));
    }

    // spec: S-0412 claim 8 (the same lobby team number starts allied; no team is not a team) and S-0414 claim 6 (the end test runs only after a defeat)
    // design: watch mode (lead request 2026-11-02, an extra not in the original): computers all on one team are refused
    #[test]
    fn a_watch_game_of_one_team_is_refused() {
        let r = rules();
        let mut s = watch_setup(&r);
        s.slots[0].team = Some(2);
        s.slots[1].team = Some(2);
        assert_eq!(s.problem(&r, &maps()), Some(Problem::AllAllied));
        assert!(s.lobby(&r, &maps()).is_err());
        // Another team, or no team, gives a hostile pair.
        s.slots[1].team = Some(3);
        assert_eq!(s.problem(&r, &maps()), None);
        s.slots[1].team = None;
        s.slots[0].team = None;
        assert_eq!(
            s.problem(&r, &maps()),
            None,
            "two on no team are not allied"
        );
        // With a person's row the rule does not apply.
        let mut p = Setup::new(&r);
        p.slots[0].team = Some(1);
        p.slots[1].team = Some(1);
        assert_eq!(p.problem(&r, &maps()), None);
    }

    // spec: S-0009 claim 19 (the persons first, then the computer players in lobby-slot order)
    #[test]
    fn with_no_person_the_house_order_is_the_computer_rows() {
        let r = rules();
        let mut s = watch_setup(&r);
        s.apply(&SetupHit::Map(1), &r, &maps());
        s.slots[3].kind = SlotKind::Ai;
        s.slots[0].colour = Some(5);
        s.slots[3].colour = Some(1);
        assert_eq!(s.house_order(), vec![0, 1, 3]);
        let lobby = s.lobby(&r, &maps()).expect("a watch game starts");
        assert!(lobby.players.iter().all(|p| p.ai));
        let names: Vec<String> = lobby.players.iter().map(|p| p.name.clone()).collect();
        assert_eq!(names, vec![ai_name(0), ai_name(1), ai_name(2)]);
    }

    #[test]
    fn problems_block_the_start() {
        let r = rules();
        let mut s = Setup::new(&r);
        s.slots[2].kind = SlotKind::Ai;
        assert_eq!(s.problem(&r, &maps()), Some(Problem::TooManyPlayers));
        s.apply(&SetupHit::Map(1), &r, &maps());
        assert_eq!(s.problem(&r, &maps()), None);
        s.slots[0].start = Some(3);
        s.slots[1].start = Some(3);
        assert_eq!(s.problem(&r, &maps()), Some(Problem::SameStart));
        s.slots[1].start = None;
        // spec: S-0412 claim 7 (a colour fixed by one player is not free for another)
        s.slots[0].colour = Some(2);
        s.slots[2].colour = Some(2);
        assert_eq!(s.problem(&r, &maps()), Some(Problem::SameColour));
        s.slots[2].colour = None;
        // Changing to a map with fewer starts makes a far start random.
        s.slots[2].kind = SlotKind::Closed;
        s.apply(&SetupHit::Map(1), &r, &maps());
        assert_eq!(s.slots[0].start, None);
        s.slots[1].kind = SlotKind::Closed;
        assert_eq!(s.problem(&r, &maps()), Some(Problem::TooFewPlayers));
        assert_eq!(s.problem(&r, &[]), Some(Problem::NoMap));
    }

    #[test]
    fn lobby_maps_every_value() {
        let r = rules();
        let mut s = Setup::new(&r);
        s.slots[0].country = Some(1);
        s.slots[0].colour = Some(5);
        s.slots[0].team = Some(2);
        s.slots[0].start = Some(1);
        s.flags[Flag::ShortGame as usize] = true;
        let l = s.lobby(&r, &maps()).unwrap();
        assert_eq!(l.players.len(), 2);
        let (p, a) = (&l.players[0], &l.players[1]);
        assert_eq!(p.name, HUMAN_NAME);
        assert!(!p.ai);
        assert_eq!(p.country, "Betaland");
        assert_eq!(p.values.colour, Some(5));
        // spec: S-0412 claim 8 (lobby team)
        assert_eq!(p.values.team, Some(2));
        // spec: S-0009 claim 17 (start position i is the i-th start entry)
        assert_eq!(p.start, Some(1));
        // spec: S-0412 claim 12 (AI houses take the computer slots)
        assert!(a.ai);
        assert_eq!(a.name, "Computer");
        // spec: S-0412 claims 6 and 7 (random choices are marked for resolve_lobby)
        assert_eq!(
            l.choices[0],
            LobbyChoice {
                country: false,
                colour: false
            }
        );
        assert_eq!(
            l.choices[1],
            LobbyChoice {
                country: true,
                colour: true
            }
        );
        // spec: S-0412 claim 1 (the lobby's setup values)
        assert_eq!(l.settings.credits, Some(1200));
        assert_eq!(l.settings.short_game, Some(true));
        assert_eq!(l.settings.superweapons, Some(true));
        assert_eq!(l.unit_count, 3);
        assert!(l.bases);
        assert_eq!(l.game_speed, 4);
    }

    // spec: S-0009 claim 19 (persons by increasing colour slot, ties to the earlier lobby slot, design, then computers in lobby-slot order; Q-1805: a person on "random" placed by the slot it was given; the draws in increasing lobby-slot order, persons and computers alike, design)
    #[test]
    fn house_order_puts_persons_by_colour_then_computers() {
        let r = rules();
        let mut s = Setup::new(&r);
        // The skirmish: the person, then the computer, in row order.
        assert_eq!(s.house_order(), vec![0, 1]);
        s.slots[2].kind = SlotKind::Human;
        s.slots[3].kind = SlotKind::Ai;
        s.slots[4].kind = SlotKind::Human;
        s.slots[0].colour = Some(5);
        s.slots[2].colour = Some(1);
        // Row 4's person on "random": placed by the slot it is given.
        let mut seen = [false; 3];
        for seed in 0..64 {
            let mut t = s.clone();
            t.resolve_colours(seed);
            let given = t.slots[4].colour.expect("a slot");
            // spec: S-0412 claim 7 (every row on "random" gets a free slot, distinct from the others)
            let mut all: Vec<u8> = t.players().filter_map(|(_, x)| x.colour).collect();
            assert_eq!(all.len(), 5);
            all.sort();
            all.dedup();
            assert_eq!(all.len(), 5);
            assert_eq!((t.slots[0].colour, t.slots[2].colour), (Some(5), Some(1)));
            let (case, order) = if given < 1 {
                (0, vec![4, 2, 0, 1, 3])
            } else if given < 5 {
                (1, vec![2, 4, 0, 1, 3])
            } else {
                (2, vec![2, 0, 4, 1, 3])
            };
            seen[case] = true;
            assert_eq!(t.house_order(), order, "given {given}");
            // The same seed resolves the same way.
            let mut u = s.clone();
            u.resolve_colours(seed);
            assert_eq!(u, t);
        }
        assert_eq!(seen, [true; 3]);
        // spec: S-0009 claim 19 (a tie between two persons goes to the earlier lobby slot, design)
        let mut tie = s.clone();
        tie.slots[4].colour = Some(1);
        assert_eq!(tie.house_order(), vec![2, 4, 0, 1, 3]);
        s.slots[4].colour = Some(3);
        assert_eq!(s.house_order(), vec![2, 4, 0, 1, 3]);
        let maps = [MapEntry {
            label: "map C".into(),
            starts: 8,
        }];
        let l = s.lobby(&r, &maps).unwrap();
        let names: Vec<&str> = l.players.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(
            names,
            ["Player", "Player 2", "Player 3", "Computer", "Computer 2"]
        );
        let colours: Vec<_> = l.players.iter().map(|p| p.values.colour).collect();
        assert_eq!(colours, [Some(1), Some(3), Some(5), None, None]);
        assert_eq!(
            s.check(r.countries.len(), maps.first()),
            s.problem(&r, &maps)
        );
    }

    #[test]
    fn game_setup_resolves_random_choices() {
        let sim = glasnost_ai::fixture::rules();
        let r = rules();
        let s = Setup::new(&r);
        let l = s.lobby(&r, &maps()).unwrap();
        let g = game_setup(&l, &sim, &r.countries, 7, 99).unwrap();
        let players: Vec<_> = g
            .houses
            .iter()
            .filter(|h| h.role == glasnost_sim::world::HouseRole::Player)
            .collect();
        assert_eq!(players.len(), 2);
        // spec: S-0412 claim 12
        assert!(!players[0].ai && players[1].ai);
        // spec: S-0412 claim 7 (random colours resolve to distinct slots 0 … 7)
        let c0 = g.skirmish.houses[0].colour.unwrap();
        let c1 = g.skirmish.houses[1].colour.unwrap();
        assert!(c0 <= 7 && c1 <= 7 && c0 != c1);
        // spec: S-0412 claim 6 (a random country is one the setup offers)
        for p in &players {
            assert!(r.countries.contains(&p.country), "{}", p.country);
        }
        assert_eq!(g.game_speed, 4);
        assert_eq!(g.seed, 7);
        // The same lobby seed resolves the same way.
        assert_eq!(game_setup(&l, &sim, &r.countries, 7, 99).unwrap(), g);
    }

    // spec: S-0412 claim 15 (the map's start-waypoint count gives the rows shown; switching to a map with fewer rows empties and hides the computer slots beyond them; no team and four teams)
    #[test]
    fn claim_15_rows_follow_the_map() {
        let r = rules();
        let mut s = Setup::new(&r);
        // Map B: four rows, a computer in the fourth.
        s.apply(&SetupHit::Map(1), &r, &maps());
        s.slots[3].kind = SlotKind::Ai;
        let (_, t) = s.view((800, 600), &r, &maps(), None);
        assert!(t.rect_of(&SetupHit::Kind(3, 1)).is_some());
        assert!(t.rect_of(&SetupHit::Kind(4, 1)).is_none());
        // Back to map A: two rows.
        s.apply(&SetupHit::Map(1), &r, &maps());
        assert_eq!(s.slots[3].kind, SlotKind::Closed);
        assert_eq!(s.slots[1].kind, SlotKind::Ai);
        let (_, t) = s.view((800, 600), &r, &maps(), None);
        assert!(t.rect_of(&SetupHit::Kind(1, 1)).is_some());
        assert!(t.rect_of(&SetupHit::Kind(2, 1)).is_none());
        // No team, then teams 1 … 4, then no team again.
        let mut teams = Vec::new();
        for _ in 0..5 {
            s.apply(&SetupHit::Team(0, 1), &r, &maps());
            teams.push(s.slots[0].team);
        }
        assert_eq!(teams, [Some(1), Some(2), Some(3), Some(4), None]);
    }

    #[test]
    fn compact_room_keeps_the_mod_name_across_title_scales() {
        let r = rules();
        let s = Setup::new(&r);
        let maps = maps();
        for title in [
            "BROWSER ROOM / Frost and Ember",
            "ROOM AB12CD34 / Second Wind v2",
        ] {
            let frame = RoomFrame {
                title: title.into(),
                ..RoomFrame::default()
            };
            for width in 320..=390 {
                let (d, _) = s.view_framed((width, 640), &r, &maps, None, Some(&frame));
                assert!(d.texts().contains(&title), "{title} at width {width}");
            }
        }
    }

    #[test]
    fn layout_offers_every_control() {
        let r = rules();
        let s = Setup::new(&r);
        let (d, t) = s.view((800, 600), &r, &maps(), None);
        assert!(d.texts().contains(&"SKIRMISH SETUP"));
        for want in [
            SetupHit::Map(1),
            SetupHit::Kind(1, 1),
            SetupHit::Country(0, -1),
            SetupHit::Colour(1, 1),
            SetupHit::Team(0, 1),
            SetupHit::Start(1, 1),
            SetupHit::Credits(1),
            SetupHit::Units(-1),
            SetupHit::Speed(1),
            SetupHit::Toggle(Flag::Crates),
            SetupHit::Fixes,
            SetupHit::Back,
            SetupHit::Start_,
        ] {
            let rect = t
                .rect_of(&want)
                .unwrap_or_else(|| panic!("{want:?} missing"));
            assert_eq!(t.hit(rect.centre()), Some(want), "{want:?} not on top");
        }
        // A closed slot offers no country.
        assert!(t.rect_of(&SetupHit::Country(3, 1)).is_none());
    }

    #[test]
    fn mod_options_are_reachable_in_skirmish_and_all_room_roles_only_when_present() {
        let rules = rules();
        let maps = maps();
        let list = Listed {
            any: true,
            shown: Shown::NONE,
            dummy: false,
            deathmatch: false,
        };
        let safe = SafeArea {
            top: 16,
            bottom: 20,
            left: 8,
            right: 8,
        };
        let mut setup = Setup::new(&rules);
        assert!(!setup.option_layout_selected);
        for enabled in [false, true] {
            if enabled {
                setup.mod_options = ModOptions::new(vec![glasnost_sim::mod_options::Entry {
                    mod_id: "waves".into(),
                    key: "enabled".into(),
                    value: Value::Bool(true),
                }])
                .unwrap();
            }
            assert_eq!(
                setup.lobby(&rules, &maps).unwrap().mod_options,
                setup.mod_options
            );
            for size in [(1024, 720), (320, 280), (640, 280)] {
                let check =
                    |t: Targets<SetupHit>| {
                        let hit = SetupHit::ModOptions;
                        let mut focus = widget::Focus::new();
                        assert_eq!(focus.set(&t, &hit), enabled);
                        assert_eq!(t.rect_of(&hit).is_some(), enabled);
                        if let Some(rect) = t.rect_of(&hit) {
                            assert_eq!(focus.nav(&t, widget::Nav::Activate), Some(hit));
                            assert_eq!(t.hit(rect.centre()), Some(hit));
                            assert!(rect.x >= safe.left && rect.right() <= size.0 - safe.right);
                            assert!(rect.y >= safe.top && rect.bottom() <= size.1 - safe.bottom);
                            assert!(t.list.iter().all(|(other, action)| *action == hit
                                || rect.intersect(other).is_empty()));
                        }
                    };
                let (_, t, _) = setup.view_listed_safe(size, safe, &rules, &maps, None, &list, 0);
                check(t);
                for host in [true, false] {
                    let frame = RoomFrame {
                        host,
                        invite: host,
                        chat: Some(RoomChat::default()),
                        ..Default::default()
                    };
                    check(
                        setup
                            .view_framed_safe(size, safe, &rules, &maps, None, Some(&frame), 0)
                            .1,
                    );
                    let seats = resume::SavedSeats {
                        room: &frame,
                        setup: &setup,
                        rules: &rules,
                        map: "Dunes",
                        tick: 17,
                        original: [None; MAX_SLOTS],
                        idle: [false; MAX_SLOTS],
                        selected: None,
                        locked_mission_seats: false,
                    };
                    check(seats.view(size, safe, None, 0).1);
                }
            }
        }
    }

    #[test]
    fn saved_seats_keep_the_tick_team_and_both_names_on_small_screens() {
        let r = rules();
        let mut s = Setup::new(&r);
        s.slots[0].team = Some(1);
        let mut f = RoomFrame {
            host: true,
            host_row: Some(0),
            mine: Some(0),
            go: "Resume".into(),
            ..Default::default()
        };
        let current = "M".repeat(24);
        let old = "W".repeat(24);
        let map = "Very long map title ".repeat(10);
        f.names[0] = Some(current.clone());
        let seats = resume::SavedSeats {
            room: &f,
            setup: &s,
            rules: &r,
            map: &map,
            tick: 1234567,
            original: [Some(&old); MAX_SLOTS],
            idle: [false; MAX_SLOTS],
            selected: None,
            locked_mission_seats: false,
        };
        for width in [320, 490, 1024] {
            let (screen, ..) = seats.view((width, 460), SafeArea::default(), None, 0);
            let text = screen.texts().join(" ");
            for detail in [
                "Very long",
                "Tick 1234567",
                "Army 1",
                "Team 1",
                "Host",
                &current,
                &old,
            ] {
                assert!(text.contains(detail), "lost {detail} at {width} in {text}");
            }
        }
    }

    #[test]
    fn saved_seats_stay_reachable_by_keyboard_and_touch_above_the_footer() {
        let r = rules();
        let mut s = Setup::new(&r);
        for slot in &mut s.slots {
            slot.kind = SlotKind::Human;
        }
        s.slots[2].kind = SlotKind::Ai;
        let mut f = RoomFrame {
            host: true,
            host_row: Some(0),
            mine: Some(0),
            invite: true,
            go: "Resume".into(),
            note: Some((
                "Invite more players or set each open seat idle.".into(),
                false,
            )),
            chat: Some(RoomChat::default()),
            ..Default::default()
        };
        f.names[0] = Some("Ann".into());
        f.names[1] = Some("Bob".into());
        for size in [(320, 460), (640, 280), (1024, 720)] {
            let safe = SafeArea {
                top: 16,
                bottom: 20,
                left: 8,
                right: 8,
            };
            let view = |scroll, selected| {
                resume::SavedSeats {
                    room: &f,
                    setup: &s,
                    rules: &r,
                    map: "Map",
                    tick: 630,
                    original: [Some("Player"); MAX_SLOTS],
                    idle: [false; MAX_SLOTS],
                    selected,
                    locked_mission_seats: false,
                }
                .view(size, safe, None, scroll)
            };
            let (_, targets, metrics, _) = view(0, None);
            let mut focus = widget::Focus::new();
            assert!(!focus.set(&targets, &SetupHit::Start_));
            assert!(!focus.set(&targets, &SetupHit::Seat(0, 2)));
            assert!(!focus.set(&targets, &SetupHit::Idle(2, true)));
            for row in 3..MAX_SLOTS {
                for action in [SetupHit::Seat(0, row), SetupHit::Idle(row, true)] {
                    assert!(focus.set(&targets, &action));
                    assert_eq!(focus.nav(&targets, widget::Nav::Activate), Some(action));
                    let rect = focus.rect(&targets).unwrap();
                    let (_, scrolled, _, _) = view(rect.y - metrics.viewport.y, None);
                    let visible = scrolled.rect_of(&action).unwrap();
                    assert_eq!(visible.h, rect.h);
                    assert_eq!(scrolled.hit(visible.centre()), Some(action));
                }
            }
            let (_, end, _, chat) = view(i32::MAX, None);
            assert!(metrics.viewport.contains(chat.unwrap().centre()));
            for action in [SetupHit::Back, SetupHit::Invite] {
                let b = end.rect_of(&action).unwrap();
                assert!(b.y >= metrics.viewport.bottom() && b.bottom() <= size.1 - safe.bottom);
                assert_eq!(end.hit(b.centre()), Some(action));
            }
            let (_, moving, _, _) = view(0, Some(0));
            assert!(focus.set(&moving, &SetupHit::Seat(0, 1)));
            assert!(focus.set(&moving, &SetupHit::Assign(0)));
            assert!(!focus.set(&moving, &SetupHit::Idle(3, true)));
        }
    }

    /// A network room: each member's targets are what it may change (our
    /// own netcode; the room enforces the same rules).
    #[test]
    fn a_room_offers_each_member_only_its_own_controls() {
        let r = rules();
        let mut s = Setup::new(&r);
        s.map = 1;
        s.slots[1].kind = SlotKind::Human;
        s.slots[2].kind = SlotKind::Ai;
        s.slots[3].kind = SlotKind::Human;
        let mut f = RoomFrame {
            title: "ROOM AB12CD34".into(),
            mod_ai: false,
            invite: false,
            names: [const { None }; MAX_SLOTS],
            ready: [false; MAX_SLOTS],
            host_row: Some(0),
            mine: Some(1),
            host: false,
            go: "Ready".into(),
            go_enabled: true,
            note: None,
            option_warning: None,
            chat: None,
        };
        f.names[0] = Some("Ann".into());
        f.names[1] = Some("Bob".into());
        f.ready[1] = true;
        let (d, t) = s.view_framed((800, 600), &r, &maps(), None, Some(&f));
        let texts = d.texts();
        for want in [
            "ROOM AB12CD34",
            "Ann",
            "Bob",
            "Open",
            "Host",
            "Ready",
            "Leave",
        ] {
            assert!(texts.contains(&want), "{want} missing: {texts:?}");
        }
        // A guest: its own row's choices, ready, leave; nothing else.
        for want in [
            SetupHit::Country(1, 1),
            SetupHit::Start(1, -1),
            SetupHit::Back,
            SetupHit::Start_,
        ] {
            assert!(t.rect_of(&want).is_some(), "{want:?} missing");
        }
        for not in [
            SetupHit::Invite,
            SetupHit::Map(1),
            SetupHit::Kind(3, 1),
            SetupHit::Kind(2, 1),
            SetupHit::Country(0, 1),
            SetupHit::Country(2, 1),
            SetupHit::Credits(1),
            SetupHit::Speed(1),
            SetupHit::Toggle(Flag::Crates),
            SetupHit::Fixes,
        ] {
            assert!(t.rect_of(&not).is_none(), "{not:?} offered to a guest");
        }
        // The host: the map, the game, the untaken and computer rows.
        f.host = true;
        f.invite = true;
        f.mine = Some(0);
        f.go = "Start game".into();
        let (_, t) = s.view_framed((800, 600), &r, &maps(), None, Some(&f));
        for want in [
            SetupHit::Invite,
            SetupHit::Map(1),
            SetupHit::Kind(3, 1),
            SetupHit::Kind(2, 1),
            SetupHit::Country(0, 1),
            SetupHit::Country(2, 1),
            SetupHit::Credits(1),
            SetupHit::Toggle(Flag::Crates),
            SetupHit::Fixes,
            SetupHit::Start_,
        ] {
            assert!(t.rect_of(&want).is_some(), "{want:?} missing for the host");
        }
        for not in [SetupHit::Kind(1, 1), SetupHit::Country(1, 1)] {
            assert!(t.rect_of(&not).is_none(), "{not:?} offered to the host");
        }
        // A note replaces the problem line; a host's problem blocks the start.
        f.note = Some(("the map hash differs from the room's".into(), true));
        s.slots[1].start = Some(0);
        s.slots[0].start = Some(0);
        let (d, t) = s.view_framed((800, 600), &r, &maps(), None, Some(&f));
        assert!(d.texts().contains(&"the map hash differs from the room's"));
        assert!(t.rect_of(&SetupHit::Start_).is_none());
        // design: #439 (a room never offers dummy mode, the host included)
        assert!(t.rect_of(&SetupHit::Dummy).is_none());
    }

    /// The skirmish screen's *Dummy mode* box (#439): off at first, shown
    /// in the settings' grid, and its game's setup has dummy mode as the
    /// box has it; the lobby of a setup alone (a room's) never has it.
    // design: #439 (the dummy-mode box of the skirmish screen)
    #[test]
    fn the_dummy_box_sets_the_game_setup() {
        let sim = glasnost_ai::fixture::rules();
        let r = rules();
        let m = maps();
        let mut shell = crate::shell::Shell::new();
        assert!(!shell.dummy, "off at first");
        shell.setup = Some(Setup::new(&r));
        shell.screen = crate::shell::Screen::Setup;
        let listed = |on: bool| Listed {
            any: true,
            shown: Shown::NONE,
            dummy: on,
            deathmatch: false,
        };
        let s = shell.setup.clone().unwrap();
        let (d, t) = s.view_listed((800, 600), &r, &m, None, &listed(false));
        assert!(d.texts().contains(&DUMMY_NAME), "{:?}", d.texts());
        let rect = t.rect_of(&SetupHit::Dummy).expect("the box");
        assert_eq!(t.hit(rect.centre()), Some(SetupHit::Dummy));
        // The plain view (a room's frame without one) has no box.
        assert!(
            s.view((800, 600), &r, &m, None)
                .1
                .rect_of(&SetupHit::Dummy)
                .is_none()
        );
        assert_eq!(shell.setup(SetupHit::Dummy, &r, &m), None);
        assert!(shell.dummy);
        let Some(crate::shell::Event::StartGame(l)) = shell.setup(SetupHit::Start_, &r, &m) else {
            panic!("the game starts");
        };
        assert!(l.dummy);
        assert!(game_setup(&l, &sim, &r.countries, 7, 99).unwrap().dummy);
        // Off again: the setup's dummy mode is off, and a setup's own lobby never has it.
        shell.dummy = false;
        shell.screen = crate::shell::Screen::Setup;
        let Some(crate::shell::Event::StartGame(l)) = shell.setup(SetupHit::Start_, &r, &m) else {
            panic!("the game starts");
        };
        assert!(!game_setup(&l, &sim, &r.countries, 7, 99).unwrap().dummy);
        assert!(!s.lobby(&r, &m).unwrap().dummy);
    }

    #[test]
    fn compact_skirmish_setup_fills_screen_with_sticky_footer_and_scrolls() {
        let r = rules();
        let m = maps();
        let s = Setup::new(&r);
        let listed = Listed {
            any: true,
            shown: Shown::NONE,
            dummy: false,
            deathmatch: false,
        };
        for size in [(360, 700), (393, 733), (480, 933), (667, 320), (852, 333)] {
            let (d, t, metrics) = s.view_listed_scrolled(size, &r, &m, None, &listed, 0);
            assert!(d.texts().contains(&"SKIRMISH SETUP"), "{size:?}");
            // Sticky Back and Start game are always in bounds and Start_ is the last focus stop.
            let back = t.rect_of(&SetupHit::Back).expect("Back visible");
            let go = t.rect_of(&SetupHit::Start_).expect("Start visible");
            assert!(back.h >= 30 && go.h >= 30, "{size:?} {back:?} {go:?}");
            assert_eq!(t.stops.last().map(|s| s.main), Some(SetupHit::Start_));
            for (rect, _) in &t.list {
                assert!(
                    rect.x >= 0 && rect.y >= 0 && rect.right() <= size.0 && rect.bottom() <= size.1,
                    "{size:?} out of bounds: {rect:?}"
                );
            }
            // Top map selector and Choose map are reachable at scroll 0.
            assert!(t.rect_of(&SetupHit::Map(1)).is_some());
            assert!(t.rect_of(&SetupHit::OpenMaps).is_some());
            // Scrolling to bottom reveals match settings/checkboxes while footer stays pinned.
            let (_, t_end, _) =
                s.view_listed_scrolled(size, &r, &m, None, &listed, metrics.max_scroll());
            assert!(t_end.rect_of(&SetupHit::Fixes).is_some(), "{size:?}");
            assert!(t_end.rect_of(&SetupHit::Start_).is_some(), "{size:?}");
        }
    }

    #[test]
    fn country_names_display_without_changing_lobby_rule_ids() {
        let mut r = rules();
        r.country_names = vec!["Northern Alpha".into(), String::new()];
        let m = maps();
        let mut s = Setup::new(&r);
        s.slots[0].country = Some(0);
        s.slots[1].country = Some(1);

        // Desktop skirmish setup renders the display name for slot 0 and raw fallback for slot 1.
        let (desk, _) = s.view((960, 600), &r, &m, None);
        assert!(desk.texts().contains(&"Northern Alpha"));
        assert!(desk.texts().contains(&"Betaland"));
        assert!(!desk.texts().contains(&"Alphaland"));

        // Compact card view renders the same display name and fallback.
        let listed = Listed {
            any: true,
            shown: Shown::NONE,
            dummy: false,
            deathmatch: false,
        };
        let (compact, _, _) = s.view_listed_scrolled((393, 733), &r, &m, None, &listed, 0);
        assert!(compact.texts().contains(&"Northern Alpha"));
        assert!(compact.texts().contains(&"Betaland"));
        assert!(!compact.texts().contains(&"Alphaland"));

        // Lobby / GameSetup still receives the authoritative raw rule IDs.
        let lobby = s.lobby(&r, &m).unwrap();
        assert_eq!(lobby.players[0].country, "Alphaland");
        assert_eq!(lobby.players[1].country, "Betaland");
    }

    #[test]
    fn named_mod_ais_cycle_display_and_sanitize_when_disabled() {
        let mut r = rules();
        r.mod_ais = vec!["Rusher".into(), "Turtle".into()];
        let m = maps();
        let mut s = Setup::new(&r);
        let base = scripts::MOD_ID_BASE;

        // Forward cycle passes through all built-ins, then Rusher, Turtle, and wraps to Default.
        let mut seen = vec![s.slots[1].ai.script];
        for _ in 0..(REGISTRY.len() + r.mod_ais.len()) {
            s.apply(&SetupHit::Script(1, 1), &r, &m);
            seen.push(s.slots[1].ai.script);
        }
        let mut expected: Vec<u8> = REGISTRY.iter().map(|e| e.id).collect();
        expected.push(base);
        expected.push(base + 1);
        expected.push(AiSeat::DEFAULT_SCRIPT);
        assert_eq!(seen, expected);

        // Backward step from Default lands on the last named mod AI ("Turtle").
        s.apply(&SetupHit::Script(1, -1), &r, &m);
        assert_eq!(s.slots[1].ai.script, base + 1);
        assert_eq!(s.lobby(&r, &m).unwrap().ai[1].script, base + 1);

        // Desktop and compact views both display the named mod AI label.
        let (desk, _) = s.view((800, 600), &r, &m, None);
        assert!(desk.texts().contains(&"Turtle"), "{:?}", desk.texts());
        let listed = Listed {
            any: true,
            shown: Shown::NONE,
            dummy: false,
            deathmatch: false,
        };
        let (compact, _, _) = s.view_listed_scrolled((360, 700), &r, &m, None, &listed, 0);
        assert!(compact.texts().contains(&"Turtle"), "{:?}", compact.texts());

        // When mods are disabled, lobby sanitizes stale mod AI seats to Default,
        // and Setup::apply / Shell::menu(MenuHit::Skirmish) / sanitize_scripts
        // all reset stale slot state cleanly.
        let plain = rules();
        assert_eq!(
            s.lobby(&plain, &m).unwrap().ai[1].script,
            AiSeat::DEFAULT_SCRIPT
        );
        let (desk_plain, _) = s.view((800, 600), &plain, &m, None);
        assert!(desk_plain.texts().contains(&"Default"));
        assert!(!desk_plain.texts().contains(&"Turtle"));

        let mut via_apply = s.clone();
        via_apply.apply(&SetupHit::Fixes, &plain, &m);
        assert_eq!(via_apply.slots[1].ai.script, AiSeat::DEFAULT_SCRIPT);

        let mut shell = crate::shell::Shell::new();
        shell.setup = Some(s.clone());
        shell.menu(crate::menu::MenuHit::Skirmish, &plain);
        assert_eq!(
            shell.setup.as_ref().unwrap().slots[1].ai.script,
            AiSeat::DEFAULT_SCRIPT
        );

        s.sanitize_scripts(&plain);
        assert_eq!(s.slots[1].ai.script, AiSeat::DEFAULT_SCRIPT);
    }

    #[test]
    fn lobby_strict_and_mission_lobby_reject_unknown_ai_and_pin_mission_defaults() {
        let mut r = rules();
        r.mod_ais = vec!["Sentinel".into()];
        let m = vec![MapEntry {
            label: "Harbor".into(),
            starts: 2,
        }];
        let mut slots = [Slot::closed(); MAX_SLOTS];
        slots[0] = Slot {
            kind: SlotKind::Human,
            country: Some(0),
            colour: Some(0),
            team: Some(1),
            start: Some(0),
            ai: AiSeat::DEFAULT,
        };
        slots[1] = Slot {
            kind: SlotKind::Ai,
            country: Some(0),
            colour: Some(1),
            team: Some(2),
            start: Some(1),
            ai: AiSeat {
                script: scripts::MOD_ID_BASE,
                difficulty: AiDifficulty::Normal,
            },
        };
        let mut pinned = Setup::mission_pinned(&r, slots, ModOptions::default());
        let lobby = pinned.mission_lobby(&r, &m).expect("valid named mod AI");
        assert!(!lobby.bases);
        assert_eq!(lobby.unit_count, 0);
        assert_eq!(lobby.settings.credits, Some(0));
        assert_eq!(lobby.settings.short_game, Some(false));
        assert_eq!(lobby.settings.crates, Some(false));
        assert_eq!(lobby.ai[1].script, scripts::MOD_ID_BASE);

        // Out-of-range mod AI index fails instead of silently falling back.
        pinned.slots[1].ai.script = scripts::MOD_ID_BASE + 1;
        assert!(pinned.lobby_strict(&r, &m).is_err());
        assert!(pinned.mission_lobby(&r, &m).is_err());

        // Unknown script id fails too.
        pinned.slots[1].ai.script = 250;
        assert!(pinned.lobby_strict(&r, &m).is_err());

        // Generated option layout is refused for mission lobbies.
        pinned.slots[1].ai.script = scripts::MOD_ID_BASE;
        pinned.option_layout_selected = true;
        assert!(pinned.mission_lobby(&r, &m).is_err());
    }

    #[test]
    fn saved_seats_locks_move_swap_claim_and_idle_for_mission_saves() {
        let r = rules();
        let mut s = Setup::new(&r);
        s.slots[0].kind = SlotKind::Human;
        s.slots[1].kind = SlotKind::Human;
        s.slots[2].kind = SlotKind::Ai;
        let mut f = RoomFrame {
            host: true,
            host_row: Some(0),
            mine: Some(0),
            invite: true,
            go: "Resume".into(),
            go_enabled: true,
            ..Default::default()
        };
        f.names[0] = Some("Alice".into());
        let seats = resume::SavedSeats {
            room: &f,
            setup: &s,
            rules: &r,
            map: "Harbor",
            tick: 120,
            original: [
                Some("Alice"),
                Some("Bob"),
                None,
                None,
                None,
                None,
                None,
                None,
            ],
            idle: [false; MAX_SLOTS],
            selected: None,
            locked_mission_seats: true,
        };
        let (draw, targets, ..) = seats.view((800, 600), SafeArea::ZERO, None, 0);
        let texts = draw.texts().join(" ");
        assert!(texts.contains("Mission seats are fixed"));
        assert!(!targets.list.iter().any(|(_, h)| matches!(
            h,
            SetupHit::Assign(_) | SetupHit::Seat(_, _) | SetupHit::Idle(_, _)
        )));
        assert!(targets.rect_of(&SetupHit::Back).is_some());
        assert!(targets.rect_of(&SetupHit::Invite).is_some());
        assert!(targets.rect_of(&SetupHit::Start_).is_some());
    }
}
