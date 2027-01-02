//! A game with its AI houses: the simulation's world plus the state of our
//! own AI for every AI house of the setup (glossary *AI house*), stepped,
//! saved and hashed together.
//!
//! The AI runs inside the tick: [`Game::step`] lets every AI house that is
//! still in the game think at the tick boundary, after the person's orders
//! for that tick were issued and before the tick runs, and issues its
//! orders through the same `orders::issue` as a person's (the legality
//! rules and the pending-order limit apply, and a refused order is simply
//! not applied). Its state is part of the saved game and of the state
//! hash, so a save in mid-game, loaded and continued, plays on alike, and
//! a replay holds the setup, mod options and the person's orders: replaying it runs
//! the AI again.
//!
//! A local mod can also supply [`gameplay`] programs. The start batch runs
//! before the first AI decision. Other batches run after simulation ticks.
//! Saves and replays identify the programs, which the caller must resupply.

use std::sync::Arc;

use glasnost_map::Map;
use glasnost_map::terrain::TileCatalogue;
use glasnost_sim::econ::victory;
use glasnost_sim::load::{LoadError, new_game, new_mission_game};
use glasnost_sim::mission::{
    MissionKey, MissionOpening, MissionRuntimeMeta, MissionSurrenderTracker,
};
use glasnost_sim::mod_options::ModOptions;
use glasnost_sim::orders::{self, Order};
use glasnost_sim::probe::{Phase, Probe};
use glasnost_sim::rules::SimRules;
use glasnost_sim::save::{self, Replay, SaveError};
use glasnost_sim::tick;
use glasnost_sim::world::{AiSeat, GameSetup, HouseId, HouseRole, World};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::brain::Brain;
use crate::gameplay::{self, Scripts};
use crate::lua::{Fault, Program};
use crate::scripts::{ScriptState, Seat};

/// A custom effect broadcasts to the combined, explicitly installed programs.
/// A listener that later faults still counts for restoring that same match.
/// The simulation checks active interests again before charging an action.
pub fn check_action_listener(
    definitions: Option<&glasnost_rules::mod_actions::ModActions>,
    subscribed: bool,
) -> Result<(), SaveError> {
    if !subscribed
        && definitions.is_some_and(|defs| {
            defs.actions
                .iter()
                .any(|a| matches!(a.effect, glasnost_rules::mod_actions::Effect::Custom))
        })
    {
        return Err(SaveError::Format(
            "Custom actions require a Gameplay Lua script subscribed to mod_action".into(),
        ));
    }
    Ok(())
}

/// Format version of a game save (the world's own save inside it carries
/// the simulation's version).
// nocite: version number of our own save format
pub const GAME_FORMAT_VERSION: u32 = 212;
// nocite: design: gameplay saves have an ordered state suffix. An older
// reader must reject the prefix rather than silently dropping the suffix.
const SCRIPTED_FORMAT: u32 = GAME_FORMAT_VERSION | (1 << 31);
// nocite: design: bit 30 announces trailing extended gameplay script state (e.g. PRNG)
const SCRIPTED_EXT_FORMAT: u32 = SCRIPTED_FORMAT | (1 << 30);
// nocite: design: #629, independent of both script bits and the inner World
const OPTIONS_BIT: u32 = 1 << 28;
// nocite: design #631 bit 27 requires Replay::mission and sole mission-bound controller
const MISSION_BIT: u32 = 1 << 27;
// nocite: design: #629, before the gameplay tag, even for an options-only mod
const OPTIONS_TAG: &str = ":mod-options-v1:";
/// Mission identity tag placed between mod options and gameplay tags in `Replay::rules_hash` (`#631`).
// nocite: design #631 mission replay identity tag
pub const MISSION_TAG: &str = ":mission-v1:";

// nocite: design #631 private compact mission checkpoint envelope magic (rejected by full-save readers)
const MISSION_CHECKPOINT_MAGIC: [u8; 4] = *b"GMCP";
// nocite: design #631 compact mission checkpoint format version
const MISSION_CHECKPOINT_VERSION: u8 = 1;
// nocite: design #631 fixed compact checkpoint header (4 magic + 1 ver + 8 prefix + 32 hash + 4 len)
const MISSION_CHECKPOINT_HEADER_LEN: usize = 49;
// nocite: design #631 bounded compact mission checkpoint body size
const MAX_MISSION_CHECKPOINT_BODY_BYTES: usize = 64 * 1024 * 1024;
// nocite: design #631 bounded journal prefix count in compact mission checkpoints
const MAX_MISSION_CHECKPOINT_PREFIX: u64 = 16_000_000;

/// Canonical mission outcome classification (`#631`), shared across live UI,
/// co-op terminal agreement, and headless replay/path tools.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MissionOutcome {
    /// Every original human won, none was defeated or surrendered, no AI won,
    /// and the mission controller did not fault.
    Success,
    /// Match finished with no winners (draw, controller fault, or all lost).
    Draw,
    /// Match finished without meeting the mission success predicate.
    Failure,
}

/// Bytes reserved beyond the world's save for the rest of a game save: a
/// first guess at the brains and the replay, not a limit.
// nocite: buffer size of our own save writer
const SAVE_ROOM: usize = 64 * 1024;

/// A running game.
pub struct Game {
    /// The simulation state.
    pub world: World,
    /// One seat per AI house, in house order: its script and difficulty
    /// and its script's state (#449).
    seats: Vec<Seat>,
    /// The setup and the person's orders.
    replay: Replay,
    /// Only a new game may accept options. Loading even a tick-zero
    /// snapshot closes this gate, so no additional save field is needed.
    options_locked: bool,
    /// Only for a selected gameplay mod. Kept apart from AI seats.
    gameplay: Option<Box<Scripts>>,
    /// Derived mission human-surrender mask and ordered digest (`#631`).
    /// Never serialized into `World` or `SavedGame`; rebuilt from verified prefix.
    mission_surrender: Option<MissionSurrenderTracker>,
}

/// The saved form of the AI's part.
#[derive(Deserialize)]
struct SavedGame<'a> {
    version: u32,
    world: &'a [u8],
    seats: Vec<Seat>,
    replay: Replay,
}

impl<'a> SavedGame<'a> {
    /// Check both headers before interpreting the tail as script state.
    /// Borrow the world so tools inspecting a save don't copy it.
    fn decode(bytes: &'a [u8]) -> Result<(Self, &'a [u8]), SaveError> {
        if bytes.starts_with(&MISSION_CHECKPOINT_MAGIC) {
            return Err(SaveError::Format(
                "compact mission checkpoint cannot be loaded as a full save".into(),
            ));
        }
        let (mut saved, tail): (Self, _) =
            postcard::take_from_bytes(bytes).map_err(|e| SaveError::Format(e.to_string()))?;
        if (saved.version & OPTIONS_BIT == 0) != saved.replay.mod_options.is_empty() {
            return Err(SaveError::Format(
                "game and replay mod option markers disagree".into(),
            ));
        }
        if (saved.version & MISSION_BIT == 0) != saved.replay.mission.is_none() {
            return Err(SaveError::Format(
                "game and replay mission markers disagree".into(),
            ));
        }
        saved.version &= !(OPTIONS_BIT | MISSION_BIT);
        if saved.replay.mission.is_some()
            && !matches!(saved.version, SCRIPTED_FORMAT | SCRIPTED_EXT_FORMAT)
        {
            return Err(SaveError::Format(
                "mission save requires scripted controller state".into(),
            ));
        }
        match saved.version {
            GAME_FORMAT_VERSION if tail.is_empty() => {}
            SCRIPTED_FORMAT | SCRIPTED_EXT_FORMAT if !tail.is_empty() => {}
            GAME_FORMAT_VERSION | SCRIPTED_FORMAT | SCRIPTED_EXT_FORMAT => {
                return Err(SaveError::Format(
                    "unexpected or missing gameplay data".into(),
                ));
            }
            version => return Err(SaveError::Format(format!("game format version {version}"))),
        }
        Ok((saved, tail))
    }
}

/// Private body encoding inside a compact mission checkpoint (`GMCP`).
/// Contains no standalone `SavedGame` header and no journal `orders` vector.
#[derive(Serialize)]
struct MissionCheckpointBodyRef<'a> {
    world: Bytes<'a>,
    seats: &'a [Seat],
    replay_version: u32,
    rules_hash: &'a str,
    map: &'a str,
    setup: &'a GameSetup,
    ticks: i32,
    mod_options: &'a ModOptions,
    mission: &'a MissionKey,
    has_ext: bool,
}

#[derive(Deserialize)]
struct MissionCheckpointBody<'a> {
    world: &'a [u8],
    seats: Vec<Seat>,
    replay_version: u32,
    rules_hash: String,
    map: String,
    setup: GameSetup,
    ticks: i32,
    mod_options: ModOptions,
    mission: MissionKey,
    has_ext: bool,
}

/// [`SavedGame`] written from borrows: the same fields in the same order,
/// so the same bytes, without copying the seats and the replay (#51).
#[derive(Serialize)]
struct SavedGameRef<'a> {
    version: u32,
    world: Bytes<'a>,
    seats: &'a [Seat],
    replay: &'a Replay,
}

/// A byte string written with the serializer's byte form. In postcard that
/// is the length and the bytes, the same encoding as a sequence of `u8`, so
/// [`SavedGame`] reads it back as a slice; it is written in one copy
/// instead of one call per byte (#131).
struct Bytes<'a>(&'a [u8]);

/// The hexadecimal text of a digest, lower case.
fn hex(digest: &[u8]) -> String {
    digest.iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write as _;
        let _ = write!(s, "{b:02x}"); // nocite: hexadecimal text of a digest
        s
    })
}

impl Serialize for Bytes<'_> {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.serialize_bytes(self.0)
    }
}

/// The seats created at the start, in house order, excluding removed houses.
fn active_ai_seats<'a>(
    world: &'a World,
    setup: &'a GameSetup,
) -> impl Iterator<Item = (HouseId, AiSeat)> + 'a {
    setup
        .houses
        .iter()
        .zip(&world.houses)
        .enumerate()
        .filter(|(_, (h, house))| h.ai && h.role == HouseRole::Player && !house.removed)
        .map(|(i, _)| (HouseId(i as u8), setup.ai_seat(i)))
}

/// How Lua programs are supplied when loading a saved game.
enum LuaSupply<'a> {
    /// Explicit default (`lua::ID`) and indexed named (`MOD_ID_BASE + i`)
    /// programs supplied by the caller.
    Explicit {
        default: Option<&'a Program>,
        named: &'a [Program],
    },
    /// Programs already verified and bound on each seat of an opening game.
    FromSeats(&'a [Seat]),
}

impl LuaSupply<'_> {
    fn has_custom(&self) -> bool {
        match self {
            Self::Explicit { default, named } => default.is_some() || !named.is_empty(),
            Self::FromSeats(seats) => seats
                .iter()
                .any(|s| matches!(s.script(), ScriptState::Lua(_))),
        }
    }
}

impl Game {
    /// Starts a game: the world from the setup, a seat for every AI house
    /// with the script and difficulty the setup gives it
    /// ([`GameSetup::ai_seat`]; #449).
    pub fn new(
        rules: Arc<SimRules>,
        map: &Map,
        map_name: &str,
        catalogue: Arc<TileCatalogue>,
        setup: GameSetup,
    ) -> Result<Self, LoadError> {
        let world = new_game(rules, map, catalogue, &setup)?;
        Ok(Self::from_start(world, map, map_name, setup))
    }

    /// Attach the same seats and replay as [`Game::new`] to the fresh
    /// world returned by [`new_game`] for this map and setup. The client
    /// already has that world for the initial drawing (design: #557).
    pub fn from_start(mut world: World, map: &Map, map_name: &str, setup: GameSetup) -> Self {
        world.v2_id_reserve = false;
        let seats = active_ai_seats(&world, &setup)
            .map(|(h, choice)| Seat::start(choice, &world, map, h))
            .collect();
        let replay = Replay::new(world.rules(), map_name, setup);
        let mut game = Self {
            world,
            seats,
            replay,
            options_locked: false,
            gameplay: None,
            mission_surrender: None,
        };
        game.refresh_replay_identity();
        game
    }

    /// Construct and launch a deterministic campaign mission from rules, map,
    /// validated [`MissionOpening`], [`MissionKey`], canonical [`ModOptions`],
    /// AI strategies, and the sole mission-bound controller (`#631`).
    #[allow(clippy::too_many_arguments)]
    pub fn new_mission(
        rules: Arc<SimRules>,
        map: &Map,
        map_name: &str,
        catalogue: Arc<TileCatalogue>,
        setup: GameSetup,
        key: MissionKey,
        opening: &MissionOpening,
        mod_options: ModOptions,
        default_ai: Option<&Program>,
        named_ais: &[Program],
        controller: &gameplay::Program,
    ) -> Result<Self, SaveError> {
        let world = new_mission_game(
            rules,
            map,
            catalogue,
            &setup,
            opening,
            controller.override_victory(),
        )
        .map_err(SaveError::Load)?;
        Self::from_mission_start(
            world,
            map,
            map_name,
            setup,
            key,
            mod_options,
            default_ai,
            named_ais,
            controller,
        )
    }

    /// One-shot verified mission opening attaching seats, options, named AI,
    /// and the sole matching mission controller to a fresh world returned by
    /// [`new_mission_game`] (`#631`).
    #[allow(clippy::too_many_arguments)]
    pub fn from_mission_start(
        mut world: World,
        map: &Map,
        map_name: &str,
        setup: GameSetup,
        key: MissionKey,
        mod_options: ModOptions,
        default_ai: Option<&Program>,
        named_ais: &[Program],
        controller: &gameplay::Program,
    ) -> Result<Self, SaveError> {
        key.validate().map_err(SaveError::Format)?;
        let Some(meta) = controller.mission_meta() else {
            return Err(SaveError::Format(
                "mission launch requires a mission-bound gameplay controller".into(),
            ));
        };
        if meta.key != key {
            return Err(SaveError::Format(
                "mission controller key disagrees with launch mission key".into(),
            ));
        }
        if tick::ticks_run(&world) != 0 {
            return Err(SaveError::Format(
                "mission launch requires a fresh tick-zero world".into(),
            ));
        }
        if !world.object_cap_active() {
            return Err(SaveError::Format(
                "mission launch world is missing opening object cap".into(),
            ));
        }
        Self::validate_mission_roster(&world, &setup, meta)?;
        for (h, choice) in active_ai_seats(&world, &setup) {
            if crate::scripts::known(choice) != choice {
                return Err(SaveError::Format(format!(
                    "unknown AI script id {} on mission house {}",
                    choice.script, h.0
                )));
            }
        }
        world.v2_id_reserve = false;
        let seats = active_ai_seats(&world, &setup)
            .map(|(h, choice)| Seat::start(choice, &world, map, h))
            .collect();
        let mut replay = Replay::new(world.rules(), map_name, setup);
        replay.mod_options = mod_options;
        replay.mission = Some(key.clone());
        let tracker = MissionSurrenderTracker::new(&key);
        let mut game = Self {
            world,
            seats,
            replay,
            options_locked: true,
            gameplay: None,
            mission_surrender: Some(tracker),
        };
        let network = game.replay.setup.skirmish.network;
        game.check_regular(network)?;
        game.apply_strategies(default_ai, named_ais)?;
        game.bind_gameplay_scripts(std::slice::from_ref(controller))?;
        game.refresh_replay_identity();
        if !game.inputs_match() {
            return Err(SaveError::Format(
                "mission opening inputs do not match".into(),
            ));
        }
        Ok(game)
    }

    fn validate_mission_roster(
        world: &World,
        setup: &GameSetup,
        meta: &MissionRuntimeMeta,
    ) -> Result<(), SaveError> {
        let total = meta.houses.len();
        let humans = usize::from(meta.human_count);
        if setup.bases
            || setup.unit_count != 0
            || setup.sandbox
            || setup.dummy
            || setup.skirmish.mode != glasnost_sim::deathmatch::Mode::Standard
        {
            return Err(SaveError::Format(
                "mission setup violates fixed campaign mode constraints".into(),
            ));
        }
        if setup.houses.len() < total || world.houses.len() != setup.houses.len() {
            return Err(SaveError::Format(
                "mission setup house count disagrees with runtime metadata".into(),
            ));
        }
        for i in 0..total {
            let sh = &setup.houses[i];
            let wh = &world.houses[i];
            let want_ai = i >= humans;
            if sh.role != HouseRole::Player
                || !sh.human
                || sh.ai != want_ai
                || wh.role != HouseRole::Player
                || wh.removed
                || wh.econ.setup.observer
                || wh.econ.setup.ai != want_ai
                || wh.econ.setup.person_played == want_ai
            {
                return Err(SaveError::Format(format!(
                    "mission player house #{i} disagrees with mission metadata"
                )));
            }
        }
        for i in total..setup.houses.len() {
            if setup.houses[i].role == HouseRole::Player
                || world.houses[i].role == HouseRole::Player
            {
                return Err(SaveError::Format(format!(
                    "unexpected extra player house at index {i} in mission game"
                )));
            }
        }
        Ok(())
    }

    /// Authoritative mission identity when this game is a campaign mission (`#631`).
    pub fn mission_key(&self) -> Option<&MissionKey> {
        self.replay.mission.as_ref()
    }

    /// Bound mission runtime metadata when this game is a campaign mission (`#631`).
    pub fn mission_meta(&self) -> Option<&MissionRuntimeMeta> {
        self.gameplay.as_deref().and_then(Scripts::mission_meta)
    }

    /// Derived human-surrender eligibility mask for a mission game (`#631`).
    pub fn mission_surrender_mask(&self) -> Option<u8> {
        self.mission_surrender
            .as_ref()
            .map(MissionSurrenderTracker::mask)
    }

    /// Derived ordered human-surrender SHA-256 history digest for a mission game (`#631`).
    // nocite: design #631 SHA-256 digest width
    pub fn mission_surrender_digest(&self) -> Option<[u8; 32]> {
        self.mission_surrender
            .as_ref()
            .map(MissionSurrenderTracker::digest)
    }

    /// Whether the mission controller has recorded a fault (`#631`).
    pub fn mission_controller_faulted(&self) -> bool {
        self.gameplay
            .as_deref()
            .is_some_and(Scripts::controller_faulted)
    }

    /// Mission completion predicate (`#631`): `Some(true)` iff the match has
    /// finished (`outcome().is_some()`), every original human house has
    /// `Verdict::Win`, no original human house is defeated or recorded in
    /// `mission_surrender`, no AI house has `Verdict::Win`, and the mission
    /// controller has not faulted. Returns `None` while unfinished or for
    /// non-mission games.
    pub fn mission_succeeded(&self) -> Option<bool> {
        let _outcome = self.outcome()?;
        let meta = self.mission_meta()?;
        let tracker = self.mission_surrender?;
        let total = meta.houses.len();
        let humans = usize::from(meta.human_count);
        let all_humans_won = (0..humans).all(|i| {
            victory::verdict(&self.world, HouseId(i as u8)) == Some(victory::Verdict::Win)
        });
        let any_human_defeated =
            (0..humans).any(|i| victory::defeated(&self.world, HouseId(i as u8)));
        let any_ai_won = (humans..total).any(|i| {
            victory::verdict(&self.world, HouseId(i as u8)) == Some(victory::Verdict::Win)
        });
        Some(
            !self.mission_controller_faulted()
                && all_humans_won
                && !any_human_defeated
                && !tracker.any_surrendered()
                && !any_ai_won,
        )
    }

    /// Canonical mission outcome classification (`Success`, `Draw`, or `Failure`)
    /// once finished (`#631`). Returns `None` while unfinished or non-mission.
    pub fn mission_outcome_summary(&self) -> Option<MissionOutcome> {
        let outcome = self.outcome()?;
        let succeeded = self.mission_succeeded()?;
        if succeeded {
            Some(MissionOutcome::Success)
        } else if outcome
            .results
            .iter()
            .all(|&(_, v)| v == victory::Verdict::Loss)
        {
            Some(MissionOutcome::Draw)
        } else {
            Some(MissionOutcome::Failure)
        }
    }

    /// Bind the match's resolved mod values once, before installing scripts
    /// or running a tick. The caller validates them against the active mods.
    /// Options also apply to matches with no gameplay programs.
    pub fn set_mod_options(&mut self, values: ModOptions) -> Result<(), SaveError> {
        if self.options_locked || tick::ticks_run(&self.world) != 0 {
            return Err(SaveError::Format(
                "mod options already fixed for this game".into(),
            ));
        }
        self.options_locked = true;
        self.replay.mod_options = values;
        self.refresh_replay_identity();
        Ok(())
    }

    fn lua_ai_tag(&self) -> Option<String> {
        let lua_seats: Vec<_> = self
            .seats
            .iter()
            .filter_map(|seat| match seat.script() {
                ScriptState::Lua(l) => Some((seat.house(), seat.choice().script, l.replay_id())),
                _ => None,
            })
            .collect();
        if lua_seats.is_empty() {
            return None;
        }
        let first_id = lua_seats[0].2;
        let single_legacy = lua_seats
            .iter()
            .all(|&(_, script, rid)| script == crate::lua::ID && rid == first_id);
        if single_legacy {
            Some(format!(
                "{}:lua:{}",
                self.world.rules().hash,
                hex(&first_id)
            ))
        } else {
            let mut h = Sha256::new();
            for &(house, script, rid) in &lua_seats {
                h.update([house.0, script]);
                h.update(rid);
            }
            Some(format!(
                "{}:luas:{}",
                self.world.rules().hash,
                hex(&h.finalize())
            ))
        }
    }

    // Keep the existing AI tag and bind mod values, mission identity, and programs independently.
    fn replay_identity(&self) -> String {
        let mut id = self
            .lua_ai_tag()
            .unwrap_or_else(|| self.world.rules().hash.clone());
        if !self.replay.mod_options.is_empty() {
            id.push_str(OPTIONS_TAG);
            id.push_str(&hex(&self.replay.mod_options.digest()));
        }
        if let Some(key) = &self.replay.mission {
            id.push_str(MISSION_TAG);
            id.push_str(&hex(&key.digest()));
        }
        if let Some(scripts) = &self.gameplay {
            id.push_str(gameplay::REPLAY_TAG);
            id.push_str(&hex(&scripts.identity()));
        }
        id
    }

    fn refresh_replay_identity(&mut self) {
        self.replay.rules_hash = self.replay_identity();
    }

    /// Whether any AI seat selects a named mod AI (`MOD_ID_BASE + i`) whose
    /// program has not yet been explicitly bound.
    pub fn has_unbound_named_ai(&self) -> bool {
        self.seats.iter().any(Seat::is_unbound_named)
    }

    fn inputs_match(&self) -> bool {
        if self.has_unbound_named_ai() {
            return false;
        }
        if self.replay_identity() != self.replay.rules_hash {
            return false;
        }
        // Gameplay programs, options, and missions apply with any opponent. The roster
        // must agree with what Seat::start would create from the replay. Retain
        // the legacy format's check of just the Lua players otherwise.
        let full_roster = self.gameplay.is_some()
            || !self.replay.mod_options.is_empty()
            || self.replay.mission.is_some();
        if self.replay.mission.is_some()
            && active_ai_seats(&self.world, &self.replay.setup)
                .any(|(_, choice)| crate::scripts::known(choice) != choice)
        {
            return false;
        }
        if full_roster {
            let setup = &self.replay.setup.houses;
            // spec: S-0009 claim 28 and S-0412 claim 12. A computer slot
            // prevents unused-house cleanup. A saved removal must never
            // let a missing AI seat agree with the recorded setup.
            let has_ai = setup.iter().any(|h| h.ai);
            if self.world.houses.len() != setup.len()
                || self.world.houses.iter().zip(setup).any(|(house, h)| {
                    house.role != h.role
                        || house.human != h.human
                        || house.econ.setup.ai != h.ai
                        || (has_ai && house.removed)
                })
            {
                return false;
            }
        }
        let expected = active_ai_seats(&self.world, &self.replay.setup)
            .map(|(house, choice)| (house, crate::scripts::known(choice)));
        let saved = self.seats.iter().map(|s| (s.house(), s.choice()));
        let relevant = |(_, choice): &(HouseId, AiSeat)| {
            full_roster || crate::scripts::is_lua_script(choice.script)
        };
        expected.filter(relevant).eq(saved.filter(relevant))
    }

    fn check_regular(&self, network: bool) -> Result<(), SaveError> {
        use glasnost_sim::deathmatch::Mode;

        // spec: S-0414 claim 1. Only a skirmish activates house testing.
        // Check the saved world as well as the replay's setup.
        let setup = &self.replay.setup;
        let econ = &self.world.econ;
        if setup.sandbox
            || setup.skirmish.network != network
            || setup.skirmish.mode != Mode::Standard
            || !econ.end.active
            || econ.settings.network != network
            || econ.settings.mode != Mode::Standard
        {
            return Err(SaveError::Format(
                "custom Lua requires a matching regular skirmish".into(),
            ));
        }
        Ok(())
    }

    /// Choose an explicitly supplied strategy for all Lua seats before
    /// the first step of a local regular skirmish. Each keeps its own memory.
    pub fn set_lua_program(&mut self, program: &Program) -> Result<(), SaveError> {
        self.set_lua_programs(Some(program), &[])
    }

    /// Choose explicitly supplied Lua strategies before the first step of a
    /// local regular skirmish: `default_program` for [`crate::lua::ID`] seats
    /// (keeping the bundled Tide strategy when `None`), and `named[i]` for
    /// each named mod AI seat (`MOD_ID_BASE + i`). Each seat keeps its own
    /// memory.
    pub fn set_lua_programs(
        &mut self,
        default_program: Option<&Program>,
        named: &[Program],
    ) -> Result<(), SaveError> {
        if self.replay.mission.is_some() {
            return Err(SaveError::Format(
                "mission Lua strategies are fixed at mission start".into(),
            ));
        }
        self.check_regular(false)?;
        if tick::ticks_run(&self.world) != 0 {
            return Err(SaveError::Format(
                "Lua strategy changed after game start".into(),
            ));
        }
        self.apply_strategies(default_program, named)?;
        self.refresh_replay_identity();
        Ok(())
    }

    fn apply_strategies(
        &mut self,
        default_program: Option<&Program>,
        named: &[Program],
    ) -> Result<(), SaveError> {
        for seat in &self.seats {
            if let Some(idx) = crate::scripts::mod_ai_index(seat.choice().script)
                && idx >= named.len()
            {
                return Err(SaveError::Format(format!(
                    "missing named Lua AI #{}",
                    idx + 1
                )));
            }
        }
        self.options_locked = true;
        for seat in &mut self.seats {
            let script = seat.choice().script;
            if let Some(idx) = crate::scripts::mod_ai_index(script) {
                if let Some(lua) = seat.lua_mut() {
                    lua.set_program(&named[idx]);
                }
                seat.mark_named_bound();
            } else if let Some(program) = default_program
                && let Some(lua) = seat.lua_mut()
            {
                lua.set_program(program);
            }
        }
        Ok(())
    }

    /// Bind the explicitly accepted room programs before lockstep starts.
    /// This separate entry point keeps local overrides out of ordinary rooms.
    /// Neither a network snapshot nor a replay can supply executable code.
    pub fn install_room_scripts(
        &mut self,
        ai: Option<&Program>,
        programs: &[gameplay::Program],
    ) -> Result<(), SaveError> {
        self.install_room_scripts_with_named(ai, &[], programs)
    }

    /// Like [`Game::install_room_scripts`], also binding indexed named mod AI
    /// strategies (`MOD_ID_BASE + i`) to their seats before lockstep starts.
    pub fn install_room_scripts_with_named(
        &mut self,
        ai: Option<&Program>,
        named_ais: &[Program],
        programs: &[gameplay::Program],
    ) -> Result<(), SaveError> {
        if self.replay.mission.is_some() {
            return Err(SaveError::Format(
                "mission scripts are fixed at mission start".into(),
            ));
        }
        self.check_regular(true)?;
        if tick::ticks_run(&self.world) != 0 || self.gameplay.is_some() {
            return Err(SaveError::Format("room scripts changed after setup".into()));
        }
        if programs.is_empty() {
            self.validate_action_scripts()?;
        }
        self.apply_strategies(ai, named_ais)?;
        if !programs.is_empty() {
            self.bind_gameplay_scripts(programs)?;
        }
        self.refresh_replay_identity();
        Ok(())
    }

    /// Disabled Lua seats and their first fault, for local diagnostics.
    pub fn lua_faults(&self) -> impl Iterator<Item = (HouseId, Fault)> + '_ {
        self.seats.iter().filter_map(|s| match s.script() {
            ScriptState::Lua(l) => l.fault().map(|f| (s.house(), f)),
            _ => None,
        })
    }

    /// Original source location for a linked strategy's recorded runtime fault.
    pub fn lua_fault_location(&self, house: HouseId) -> Option<String> {
        let seat = self.seats.iter().find(|s| s.house() == house)?;
        let ScriptState::Lua(lua) = seat.script() else {
            return None;
        };
        let Fault::Runtime(Some(line)) = lua.fault()? else {
            return None;
        };
        lua.program().lines.location(line)
    }

    /// Install the selection's ordered gameplay programs before tick zero.
    /// Unlike a strategy these require no AI seats.
    pub fn set_gameplay_scripts(
        &mut self,
        programs: &[gameplay::Program],
    ) -> Result<(), SaveError> {
        if self.replay.mission.is_some() {
            return Err(SaveError::Format(
                "mission controller is fixed at mission start".into(),
            ));
        }
        self.check_regular(false)?;
        if tick::ticks_run(&self.world) != 0 {
            return Err(SaveError::Format(
                "gameplay scripts changed after game start".into(),
            ));
        }
        self.bind_gameplay_scripts(programs)?;
        self.refresh_replay_identity();
        Ok(())
    }

    fn bind_gameplay_scripts(&mut self, programs: &[gameplay::Program]) -> Result<(), SaveError> {
        let scripts = Box::new(Scripts::new(programs)?);
        match (&self.replay.mission, scripts.mission_meta()) {
            (Some(key), Some(meta)) if meta.key == *key => {}
            (None, None) => {}
            _ => {
                return Err(SaveError::Format(
                    "mission controller requires matching mission game opening".into(),
                ));
            }
        }
        check_action_listener(
            glasnost_sim::mod_actions::definitions(&self.world),
            scripts.subscribes_mod_action(),
        )?;
        Self::reserve_gameplay_ids(&mut self.world, &scripts)?;
        let override_v = scripts.override_victory();
        let mod_hud = scripts.has_hud().then(|| {
            Box::new(glasnost_sim::mod_hud::State::new(
                scripts.hud_eligible_mask(),
                scripts.hud_subscriber_mask(),
            ))
        });
        self.options_locked = true;
        self.gameplay = Some(scripts);
        self.world.mod_hud = mod_hud;
        if override_v {
            self.world.gameplay_ext_mut().override_victory = true;
        } else if let Some(ext) = self.world.gameplay_ext.as_deref_mut() {
            ext.override_victory = false;
            self.world.prune_gameplay_ext();
        }
        Ok(())
    }

    // The reservation follows the approved programs, including on restore.
    // Only the first successful v2 mutation enables the other simulation limits.
    fn reserve_gameplay_ids(world: &mut World, scripts: &Scripts) -> Result<(), SaveError> {
        let reserve = scripts.has_v2();
        if reserve && world.next_id == u32::MAX {
            return Err(SaveError::Format(
                "v2 gameplay requires next_id below u32::MAX".into(),
            ));
        }
        world.v2_id_reserve = reserve;
        Ok(())
    }

    /// Validate the complete program selection, including a rules-only mod.
    pub fn validate_action_scripts(&self) -> Result<(), SaveError> {
        check_action_listener(
            glasnost_sim::mod_actions::definitions(&self.world),
            self.gameplay
                .as_deref()
                .is_some_and(Scripts::subscribes_mod_action),
        )
    }

    /// Number installed, including any programs stopped by faults.
    pub fn gameplay_script_count(&self) -> usize {
        self.gameplay.as_ref().map_or(0, |scripts| scripts.len())
    }

    /// Successful batches per gameplay program, in execution order since
    /// match start or restore. These diagnostics never enter saves or hashes.
    pub fn gameplay_activations(&self) -> &[u64] {
        self.gameplay.as_deref().map_or(&[], Scripts::activations)
    }

    /// One-based manifest position, batch tick (zero at start) and reason
    /// for each stopped script.
    pub fn gameplay_faults(&self) -> impl Iterator<Item = (usize, i32, gameplay::Fault)> + '_ {
        self.gameplay.iter().flat_map(|scripts| scripts.faults())
    }

    /// Optional non-serialized diagnostic detail (e.g. exhausted budget
    /// category and limit) for 1-based gameplay script `index`.
    pub fn gameplay_fault_detail(&self, index: usize) -> Option<&str> {
        self.gameplay
            .as_ref()
            .and_then(|scripts| scripts.fault_detail(index))
    }

    /// Original source location for a linked gameplay fault (one-based index).
    pub fn gameplay_fault_location(&self, index: usize) -> Option<String> {
        self.gameplay.as_ref()?.fault_location(index)
    }

    /// Short presentation-only messages from the most recent tick.
    pub fn gameplay_notices(&self) -> &[String] {
        self.gameplay
            .as_ref()
            .map_or(&[], |scripts| scripts.notices.as_slice())
    }

    /// Drain developer log lines emitted by gameplay scripts via `game.log(...)`.
    /// Each entry is `(1-based script index, message)`. Never serialized or hashed.
    pub fn take_gameplay_logs(&mut self) -> Vec<(usize, String)> {
        self.gameplay
            .as_mut()
            .map_or_else(Vec::new, |scripts| std::mem::take(&mut scripts.logs))
    }

    /// Drain developer log lines emitted by Lua AI seats via `game.log(...)`.
    /// Each entry is `(house, message)`. Never serialized or hashed.
    pub fn take_ai_logs(&mut self) -> Vec<(HouseId, String)> {
        let mut out = Vec::new();
        for seat in &mut self.seats {
            let house = seat.house();
            if let Some(lua) = seat.lua_mut() {
                for line in lua.take_logs() {
                    out.push((house, line));
                }
            }
        }
        out
    }

    /// Issues a person's order in the current tick; it is recorded in the
    /// replay when the simulation takes it. A game that is over (S-0414)
    /// takes none.
    pub fn issue(&mut self, house: HouseId, order: Order) -> bool {
        // spec: S-0414 claim 8 (no tick runs after the final one, so an order given then would never apply)
        // design: own AI (#462): refused, so the pending orders, the replay and the hash stay those the replay ends on
        if self.outcome().is_some() {
            return false;
        }
        let taken = orders::issue(&mut self.world, house, order.clone());
        if taken {
            let tick = self.world.tick;
            if let (Some(tracker), Some(meta)) = (
                &mut self.mission_surrender,
                self.gameplay.as_deref().and_then(Scripts::mission_meta),
            ) {
                let order_index = self.replay.orders.len() as u64;
                debug_assert_eq!(
                    self.replay.orders.partition_point(|o| o.0 <= tick),
                    self.replay.orders.len()
                );
                tracker.record_if_human_surrender(
                    order_index,
                    tick,
                    house,
                    &order,
                    meta.human_count,
                );
            }
            self.replay.record(tick, house, order);
        }
        taken
    }

    /// Runs one tick. The AI houses think, then the simulation steps and
    /// gameplay scripts receive their subscribed events.
    pub fn step(&mut self) {
        self.step_with(&mut ());
    }

    /// [`Game::step`], telling `p` where the tick is (the tools' benchmark,
    /// `glasnost_sim::probe`); `p` reads nothing and changes nothing. Once
    /// the game is over (S-0414) a step does nothing, so the state stays the
    /// one its replay ends on.
    pub fn step_with<P: Probe>(&mut self, p: &mut P) {
        self.step_inner(p, |_| {});
    }

    /// Like [`Game::step`], with a read-only look at the accepted orders
    /// after all AI houses think, before the simulation consumes them.
    /// The watch camera keeps its own observations outside the game.
    pub fn step_observing(&mut self, observe: impl FnOnce(&World)) {
        self.step_inner(&mut (), observe);
    }

    fn mission_guard_after_dispatch(&mut self) {
        let Some(meta) = self.gameplay.as_deref().and_then(Scripts::mission_meta) else {
            return;
        };
        if self.world.econ.end.committed || self.world.econ.end.finished {
            return;
        }
        let faulted = self
            .gameplay
            .as_deref()
            .is_some_and(Scripts::controller_faulted);
        let all_humans_lost_under_override = self.world.override_victory()
            && (0..meta.human_count).all(|i| !victory::contender(&self.world, HouseId(i)));
        if faulted || all_humans_lost_under_override {
            // nocite: design #631 deterministic draw/loss end when controller faults or all humans lose under override
            victory::declare_outcome(&mut self.world, &[]);
        }
    }

    fn step_inner<P: Probe>(&mut self, p: &mut P, observe: impl FnOnce(&World)) {
        // design: own AI (#51): the simulation runs its final tick again when
        // stepped after it (the tick number stays), and the AI would think
        // again, while the replay's tick count stays put
        if self.outcome().is_some() {
            return;
        }
        self.world.reset_scripted_secondary();
        let seed = self.replay.setup.seed;
        if let Some(scripts) = &mut self.gameplay {
            scripts.before_tick(&mut self.world, seed, &self.replay.mod_options);
        }
        self.mission_guard_after_dispatch();
        let on = p.on();
        // design: own AI (AP1's seam): one pass over the objects builds a
        // shared per-tick roster when the first seat thinks; the seats'
        // orders do not change the objects (`scripted::TickRoster`). The
        // bench counts the pass in that first brain's AI time.
        let mut roster: Option<Arc<crate::scripted::TickRoster>> = None;
        // The former per-house list was consumed by its first seat,
        // even on a skipped Raptor tick. Loaded saves can repeat a seat.
        let mut consumed = [false; u8::MAX as usize + 1];
        for b in &mut self.seats {
            let h = b.house();
            if victory::defeated(&self.world, h) || self.world.houses[usize::from(h.0)].removed {
                continue;
            }
            if on {
                p.mark(Phase::Think(h.0));
            }
            if glasnost_sim::deathmatch::active(&self.world) {
                if !crate::scripted::thinks_at(h, self.world.tick) {
                    continue;
                }
                let roster = roster.get_or_insert_with(|| {
                    if on {
                        p.mark(Phase::Part("ai:own_by_house"));
                    }
                    crate::scripted::TickRoster::new(&self.world)
                });
                for order in crate::deathmatch::think_with_roster(
                    &self.world,
                    h,
                    self.replay.setup.seed,
                    Arc::clone(roster),
                ) {
                    orders::issue(&mut self.world, h, order);
                }
                continue;
            }
            let repeated = std::mem::replace(&mut consumed[usize::from(h.0)], true);
            if !b.needs_tick(&self.world) {
                continue;
            }
            // An ordinary order, regenerated by the seat during replay.
            if let Some(rules) = glasnost_sim::upgrades::rules(&self.world)
                && let Some(o) = rules
                    .offers
                    .iter()
                    .find(|o| glasnost_sim::upgrades::can_buy(&self.world, h, o.effect))
            {
                let effect = o.effect;
                orders::issue(&mut self.world, h, Order::BuyUpgrade(effect));
            }
            let orders = if matches!(b.script(), ScriptState::Lua(_)) {
                // Lua builds its own filtered snapshot. No shared roster needed.
                b.think(&self.world, None, p)
            } else if repeated {
                b.think(&self.world, Some(Arc::from([])), p)
            } else {
                let roster = roster.get_or_insert_with(|| {
                    if on {
                        p.mark(Phase::Part("ai:own_by_house"));
                    }
                    crate::scripted::TickRoster::new(&self.world)
                });
                b.think_with_roster(&self.world, Arc::clone(roster), p)
            };
            if on {
                p.mark(Phase::Issue);
            }
            for o in orders {
                orders::issue(&mut self.world, h, o);
            }
        }
        // spec: S-0213 claims 1 and 2 (pending orders, including their limit)
        observe(&self.world);
        tick::step_with_continued_budget(&mut self.world, p);
        if let Some(scripts) = &mut self.gameplay {
            scripts.after_tick(&mut self.world, seed, &self.replay.mod_options);
            // Commands can remove or transform an ability source between ticks.
            glasnost_sim::mod_actions::maintain(&mut self.world);
        }
        self.mission_guard_after_dispatch();
        self.replay.ticks = tick::ticks_run(&self.world);
        if self.replay.mission.is_some()
            && self.world.econ.end.finished
            && let Some(outcome) = victory::outcome(&self.world)
        {
            let listed: Vec<HouseId> = outcome.results.iter().map(|&(h, _)| h).collect();
            // spec: S-0414 claim 23 (idempotent terminal score finalization in house order)
            glasnost_sim::econ::stats::finish(&mut self.world, &listed);
        }
    }

    /// The game's result once it is over (S-0414).
    pub fn outcome(&self) -> Option<victory::Outcome> {
        victory::outcome(&self.world)
    }

    /// Special-ability orders (M6c) for each of [`Game::base_brains`] in house order.
    pub fn special_uses(&self) -> Vec<(HouseId, crate::special::Uses)> {
        self.base_brains()
            .into_iter()
            .map(|b| (b.house(), b.special_uses()))
            .collect()
    }

    /// A counts-only diagnostic line for each of [`Game::base_brains`] in house order.
    pub fn diagnose(&self) -> Vec<(HouseId, String)> {
        self.base_brains()
            .into_iter()
            .map(|b| (b.house(), b.diagnose(&self.world)))
            .collect()
    }

    /// Anti-air observations for each of [`Game::base_brains`] in house order.
    pub fn antiair_probes(&self) -> Vec<(HouseId, crate::antiair::Probe)> {
        self.base_brains()
            .into_iter()
            .map(|b| (b.house(), b.antiair_probe(&self.world)))
            .collect()
    }

    /// Expansion observations for each of [`Game::base_brains`] in house order.
    pub fn expansion_probes(&self) -> Vec<(HouseId, crate::brain::ExpansionProbe)> {
        self.base_brains()
            .into_iter()
            .map(|b| (b.house(), b.expansion_probe(&self.world)))
            .collect()
    }

    /// Economy observations for each of [`Game::base_brains`] in house order.
    pub fn economy_probes(&self) -> Vec<String> {
        self.base_brains()
            .into_iter()
            .map(|b| b.economy_probe(&self.world))
            .collect()
    }

    /// What each of [`Game::base_brains`] waits for when broke (M8 step B10), in house order.
    pub fn broke_probes(&self) -> Vec<(HouseId, crate::brain::BrokeProbe)> {
        self.base_brains()
            .into_iter()
            .map(|b| (b.house(), b.broke_probe(&self.world)))
            .collect()
    }

    /// The AI houses.
    pub fn ai_houses(&self) -> Vec<HouseId> {
        self.seats.iter().map(Seat::house).collect()
    }

    /// The AI houses' seats, in house order: script, difficulty and the
    /// script's state (read only: the desync tool's field-by-field view,
    /// M9 N4; #449).
    pub fn seats(&self) -> &[Seat] {
        &self.seats
    }

    /// The brains of the AI houses the default script plays, in house
    /// order (read only: the local-lane reports and the tests).
    pub fn brains(&self) -> Vec<&Brain> {
        self.seats
            .iter()
            .filter_map(|s| s.script().brain())
            .collect()
    }

    /// The base brains, in house order, for diagnostics. A Lua seat has
    /// no underlying Rust brain. Use [`Game::seats`] for every house.
    pub fn base_brains(&self) -> Vec<&Brain> {
        // design: own AI (#465): include scripts that wrap the base brain.
        self.seats
            .iter()
            .filter_map(|s| match s.script() {
                ScriptState::Default(b) => Some(b),
                ScriptState::Siege(s) => Some(s.base()),
                ScriptState::Vanguard(v) => Some(v.base()),
                ScriptState::Raptor(r) => Some(r.base()),
                ScriptState::Lua(_) => None,
            })
            .collect()
    }

    /// The AI's state as hashed: with every seat on the default script at
    /// normal, the brains alone, so that such a game hashes as it did
    /// before the seats existed (#449); else the seats with their choices.
    fn ai_state_bytes(&self) -> Vec<u8> {
        if self.seats.iter().all(|s| s.choice().is_default()) {
            postcard::to_allocvec(&self.brains())
        } else {
            postcard::to_allocvec(&self.seats)
        }
        .expect("the AI state serializes")
    }

    /// The replay so far, including the fixed mod options and the person's orders.
    pub fn replay(&self) -> &Replay {
        &self.replay
    }

    /// The state hash of the world, AI seats, mod options and gameplay scripts.
    pub fn state_hash(&self) -> String {
        self.hash_with(&save::state_hash(&self.world))
    }

    /// The game's raw 32-byte state hash from the world's hex hash.
    // nocite: design #631 SHA-256 state hash digest
    fn hash_bytes_with(&self, world_hash: &str) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(world_hash.as_bytes());
        h.update(self.ai_state_bytes());
        if !self.replay.mod_options.is_empty() {
            h.update(b"\0mod-options-v1\0");
            h.update(
                postcard::to_allocvec(&self.replay.mod_options).expect("mod options serialize"),
            );
        }
        if let Some(key) = &self.replay.mission {
            let tracker = self
                .mission_surrender
                .expect("mission game always tracks human surrender");
            // nocite: design #631 mission key + derived surrender mask and history digest
            h.update(b"\0mission-v1\0");
            h.update(key.digest());
            h.update([tracker.mask()]);
            h.update(tracker.digest());
        }
        if let Some(scripts) = &self.gameplay {
            h.update(b"\0gameplay\0");
            h.update(scripts.encode(Vec::new()));
            if scripts.has_v2() {
                h.update(b"\0seed\0");
                h.update(self.replay.setup.seed.to_le_bytes());
            }
        }
        h.finalize().into()
    }

    /// The game's state hash from the world's.
    fn hash_with(&self, world_hash: &str) -> String {
        hex(&self.hash_bytes_with(world_hash))
    }

    fn format_version(&self) -> u32 {
        let mut version = match &self.gameplay {
            Some(scripts) if scripts.has_ext_state() => SCRIPTED_EXT_FORMAT,
            Some(_) => SCRIPTED_FORMAT,
            None => GAME_FORMAT_VERSION,
        };
        if !self.replay.mod_options.is_empty() {
            version |= OPTIONS_BIT;
        }
        if self.replay.mission.is_some() {
            version |= MISSION_BIT;
        }
        version
    }

    fn finish_save(&self, bytes: Vec<u8>) -> Vec<u8> {
        match &self.gameplay {
            Some(scripts) => scripts.encode(bytes),
            None => bytes,
        }
    }

    /// [`Game::save`] and [`Game::state_hash`] together, the world
    /// serialized once for both: the same bytes and the same hash as the
    /// two calls give (#565). Writes the world straight into a capacity-hinted
    /// save buffer while feeding the exact same state bytes to SHA-256 in the
    /// same pass.
    pub fn save_and_state_hash(&self) -> (Vec<u8>, String) {
        self.save_and_state_hash_with_hint(self.world_save_hint())
    }

    /// Capacity estimate for the serialized world save bytes, avoiding
    /// repeated `Vec` doublings during checkpoint serialization.
    fn world_save_hint(&self) -> usize {
        // The two synthetic skirmishes use about 45 bytes per cell
        // with two shrouds. Each shroud adds three dense tables whose
        // entries usually fit in one postcard byte. The fixed allowance
        // for the replay and seats is added only by the outer writer.
        // nocite: estimates for our own save buffer
        const CELL_BYTES: usize = 39;
        const SHROUD_BYTES: usize = 3; // nocite: our own save buffer
        const OBJECT_BYTES: usize = 320; // nocite: our own save buffer
        let cells = self.world.cells.grid.len();
        let shroud_houses = self
            .world
            .econ
            .shroud
            .houses
            .iter()
            .filter(|h| h.is_some())
            .count();
        cells
            .saturating_mul(CELL_BYTES + shroud_houses * SHROUD_BYTES)
            .saturating_add(self.world.objects.len().saturating_mul(OBJECT_BYTES))
    }

    fn save_and_state_hash_with_hint(&self, world_hint: usize) -> (Vec<u8>, String) {
        // nocite: postcard varint bound (5 bytes for u32 + 10 bytes for u64)
        const MAX_HEADER: usize = 16;
        // nocite: buffer size of our own save writer (chunk fed to SHA-256 while cache-hot)
        const HASH_CHUNK: usize = 16 * 1024;

        /// Postcard flavor that writes world bytes directly into the pre-sized
        /// output buffer while teeing completed [`HASH_CHUNK`]-byte runs into
        /// `Sha256` in the same pass.
        struct TeeHash {
            buf: Vec<u8>,
            hashed: usize,
            next_flush: usize,
            hash: Sha256,
        }

        impl TeeHash {
            fn new(buf: Vec<u8>) -> Self {
                let hashed = buf.len();
                Self {
                    buf,
                    hashed,
                    next_flush: hashed.saturating_add(HASH_CHUNK),
                    hash: Sha256::new(),
                }
            }

            #[cold]
            #[inline(never)]
            fn flush(&mut self) {
                if self.hashed < self.buf.len() {
                    self.hash.update(&self.buf[self.hashed..]);
                    self.hashed = self.buf.len();
                }
                self.next_flush = self.hashed.saturating_add(HASH_CHUNK);
            }
        }

        impl postcard::ser_flavors::Flavor for TeeHash {
            type Output = (Vec<u8>, Sha256);

            #[inline(always)]
            fn try_push(&mut self, data: u8) -> postcard::Result<()> {
                self.buf.push(data);
                if self.buf.len() >= self.next_flush {
                    self.flush();
                }
                Ok(())
            }

            #[inline(always)]
            fn try_extend(&mut self, data: &[u8]) -> postcard::Result<()> {
                self.buf.extend_from_slice(data);
                if self.buf.len() >= self.next_flush {
                    self.flush();
                }
                Ok(())
            }

            fn finalize(mut self) -> postcard::Result<Self::Output> {
                self.flush();
                Ok((self.buf, self.hash))
            }
        }

        let mut hdr_buf = [0u8; MAX_HEADER];
        let est_hdr_len =
            postcard::to_slice(&(self.format_version(), world_hint as u64), &mut hdr_buf)
                .expect("the game header serializes")
                .len();

        let mut out = Vec::with_capacity(
            est_hdr_len
                .saturating_add(world_hint)
                .saturating_add(SAVE_ROOM),
        );
        // Reserve space for `(GAME_FORMAT_VERSION, world_len)` so `world` is
        // written straight into the final buffer without a second full copy
        // whenever the predicted varint length matches.
        out.resize(est_hdr_len, 0);
        out = postcard::to_extend(
            &(
                save::format_version(&self.world),
                self.world.rules().hash.as_str(),
            ),
            out,
        )
        .expect("the save head serializes");

        let (mut out, world_sha) =
            postcard::serialize_with_flavor(&save::state(&self.world), TeeHash::new(out))
                .expect("the game state serializes");

        let world_len = out.len() - est_hdr_len;
        let hdr = postcard::to_slice(&(self.format_version(), world_len as u64), &mut hdr_buf)
            .expect("the game header serializes");
        let actual_hdr_len = hdr.len();
        if actual_hdr_len < est_hdr_len {
            out.copy_within(est_hdr_len.., actual_hdr_len);
            out.truncate(actual_hdr_len + world_len);
        } else if actual_hdr_len > est_hdr_len {
            out.resize(actual_hdr_len + world_len, 0);
            out.copy_within(est_hdr_len..est_hdr_len + world_len, actual_hdr_len);
        }
        out[..actual_hdr_len].copy_from_slice(hdr);

        out = postcard::to_extend(&(&self.seats, &self.replay), out).expect("the game serializes");
        out = self.finish_save(out);
        // Evidence retains this allocation. A small underestimate can double
        // it on the final append. Leave normally sized buffers untouched.
        if out.capacity() - out.len() > SAVE_ROOM {
            out.shrink_to_fit();
        }

        let world_hash = hex(&world_sha.finalize());
        (out, self.hash_with(&world_hash))
    }

    /// Saves the game.
    pub fn save(&self) -> Vec<u8> {
        self.save_from(&save::save(&self.world))
    }

    /// A replay seek point. The caller retains the journal once, separately,
    /// and records its exact length here (possibly mid-tick).
    ///
    /// For ordinary games, the bytes have the ordinary save layout with an
    /// empty order list. For mission games (`#631` R5 P2), emits a private
    /// versioned `GMCP` envelope carrying the exact prefix count and expected
    /// state hash with no standalone `SavedGame` header or `orders` vector;
    /// full-save decoders reject `GMCP` even at zero orders. Never distribute
    /// a checkpoint as a standalone save.
    // nocite: design #631 GMCP compact mission checkpoint writer
    pub fn checkpoint(&self) -> Vec<u8> {
        let r = &self.replay;
        if let Some(mission) = &r.mission {
            // Serialize the world once and hash its state slice directly.
            let head = postcard::to_allocvec(&(
                save::format_version(&self.world),
                self.world.rules().hash.as_str(),
            ))
            .expect("the save head serializes");
            let head_len = head.len();
            let world_bytes =
                postcard::to_extend(&save::state(&self.world), head).expect("the world serializes");
            let world_hash = hex(&Sha256::digest(&world_bytes[head_len..]));
            let expected_hash = self.hash_bytes_with(&world_hash);
            let scripts = self
                .gameplay
                .as_deref()
                .expect("mission game always carries its mission controller");
            let body_prefix = postcard::to_allocvec(&MissionCheckpointBodyRef {
                world: Bytes(&world_bytes),
                seats: &self.seats,
                replay_version: r.version,
                rules_hash: &r.rules_hash,
                map: &r.map,
                setup: &r.setup,
                ticks: r.ticks,
                mod_options: &r.mod_options,
                mission,
                has_ext: scripts.has_ext_state(),
            })
            .expect("mission checkpoint body serializes");
            let body = scripts.encode(body_prefix);
            let body_len = u32::try_from(body.len()).expect("mission checkpoint body fits u32");
            let mut out = Vec::with_capacity(MISSION_CHECKPOINT_HEADER_LEN + body.len());
            out.extend_from_slice(&MISSION_CHECKPOINT_MAGIC);
            out.push(MISSION_CHECKPOINT_VERSION);
            out.extend_from_slice(&(r.orders.len() as u64).to_le_bytes());
            out.extend_from_slice(&expected_hash);
            out.extend_from_slice(&body_len.to_le_bytes());
            out.extend_from_slice(&body);
            return out;
        }
        let header = Replay {
            version: r.version,
            rules_hash: r.rules_hash.clone(),
            map: r.map.clone(),
            setup: r.setup.clone(),
            orders: Vec::new(),
            ticks: r.ticks,
            mod_options: r.mod_options.clone(),
            mission: None,
        };
        self.save_with(&save::save(&self.world), &header)
    }

    /// The saved game around the world's saved bytes.
    fn save_from(&self, world: &[u8]) -> Vec<u8> {
        self.save_with(world, &self.replay)
    }

    fn save_with(&self, world: &[u8], replay: &Replay) -> Vec<u8> {
        // The world's bytes and room for the rest, so the output grows
        // rarely (#131).
        let room = world.len() + SAVE_ROOM;
        let bytes = postcard::to_extend(
            &SavedGameRef {
                version: self.format_version(),
                world: Bytes(world),
                seats: &self.seats,
                replay,
            },
            Vec::with_capacity(room),
        )
        .expect("the game serializes");
        self.finish_save(bytes)
    }

    /// Do the game and journal headers request gameplay programs? Tools that cannot
    /// supply them can explain this before looking for a mod's map or rules.
    /// The full save is still validated by [`Game::load_with_scripts`].
    pub fn save_requires_gameplay(bytes: &[u8]) -> bool {
        SavedGame::decode(bytes).is_ok_and(|(s, _)| s.version != GAME_FORMAT_VERSION)
    }

    /// Inspect a saved game's seats without reconstructing the world, returning
    /// `(has_default_lua_seat, has_named_lua_seat)`.
    pub fn save_lua_seat_usage(bytes: &[u8]) -> Result<(bool, bool), SaveError> {
        let (s, _) = SavedGame::decode(bytes)?;
        let has_default = s
            .seats
            .iter()
            .any(|seat| seat.choice().script == crate::lua::ID);
        let has_named = s
            .seats
            .iter()
            .any(|seat| crate::scripts::mod_ai_index(seat.choice().script).is_some());
        Ok((has_default, has_named))
    }

    /// Loads a game saved by [`Game::save`] under the same rules.
    pub fn load(
        bytes: &[u8],
        rules: Arc<SimRules>,
        catalogue: Arc<TileCatalogue>,
    ) -> Result<Self, SaveError> {
        // Script-free diagnostics, including desync bundles, do not have a
        // live room to supply the mode. Accept either recorded mode here,
        // checking it against the world. Room restore still requires the
        // independently verified opening and its exact options.
        let saved = SavedGame::decode(bytes)?;
        let setup = &saved.0.replay.setup;
        let network = setup.skirmish.network
            && (!saved.0.replay.mod_options.is_empty() || Self::actions_enabled(&rules, setup));
        Self::load_selected(
            saved,
            rules,
            catalogue,
            LuaSupply::Explicit {
                default: None,
                named: &[],
            },
            &[],
            network,
        )?
        .check_pending()
    }

    fn actions_enabled(rules: &SimRules, setup: &GameSetup) -> bool {
        rules.mod_action_definitions().is_some()
            && !setup.sandbox
            && setup.skirmish.mode == glasnost_sim::deathmatch::Mode::Standard
    }

    /// Load with the local strategy used at game start. A save supplies
    /// only its identity, never source, a path or bytecode.
    pub fn load_with_lua(
        bytes: &[u8],
        rules: Arc<SimRules>,
        catalogue: Arc<TileCatalogue>,
        program: Option<&Program>,
    ) -> Result<Self, SaveError> {
        Self::load_with_scripts(bytes, rules, catalogue, program, &[])
    }

    /// Restore a local game with the exact selected AI strategy and ordered
    /// gameplay programs. A save supplies neither code nor filenames.
    pub fn load_with_scripts(
        bytes: &[u8],
        rules: Arc<SimRules>,
        catalogue: Arc<TileCatalogue>,
        program: Option<&Program>,
        scripts: &[gameplay::Program],
    ) -> Result<Self, SaveError> {
        Self::load_with_all_scripts(bytes, rules, catalogue, program, &[], scripts)
    }

    /// Restore a local game with the exact selected default AI strategy,
    /// indexed named mod AI strategies (`MOD_ID_BASE + i`), and ordered
    /// gameplay programs. A save supplies neither code nor filenames.
    pub fn load_with_all_scripts(
        bytes: &[u8],
        rules: Arc<SimRules>,
        catalogue: Arc<TileCatalogue>,
        program: Option<&Program>,
        named_ais: &[Program],
        scripts: &[gameplay::Program],
    ) -> Result<Self, SaveError> {
        Self::load_with_all_scripts_for_mode(
            bytes, rules, catalogue, program, named_ais, scripts, false,
        )
    }

    /// Restore a game for either a local skirmish (`network = false`) or a
    /// network skirmish (`network = true`) with explicitly supplied default AI,
    /// named mod AI strategies (`MOD_ID_BASE + i`), and gameplay programs.
    pub fn load_with_all_scripts_for_mode(
        bytes: &[u8],
        rules: Arc<SimRules>,
        catalogue: Arc<TileCatalogue>,
        program: Option<&Program>,
        named_ais: &[Program],
        scripts: &[gameplay::Program],
        network: bool,
    ) -> Result<Self, SaveError> {
        Self::load_selected(
            SavedGame::decode(bytes)?,
            rules,
            catalogue,
            LuaSupply::Explicit {
                default: program,
                named: named_ais,
            },
            scripts,
            network,
        )?
        .check_pending()
    }

    fn check_pending(self) -> Result<Self, SaveError> {
        if self.world.mod_actions.is_some() && !self.replay.pending_matches(&self.world) {
            return Err(SaveError::Format(
                "pending orders and action game journal differ".into(),
            ));
        }
        if self.replay.mission.is_some() {
            if !self.replay.pending_matches(&self.world) {
                return Err(SaveError::Format(
                    "pending orders and mission journal differ".into(),
                ));
            }
            if self.replay.orders.iter().any(|(_, h, _)| {
                !self
                    .world
                    .houses
                    .get(usize::from(h.0))
                    .is_some_and(|house| house.role == HouseRole::Player)
            }) {
                return Err(SaveError::Format(
                    "mission journal contains order for non-player house".into(),
                ));
            }
        }
        Ok(self)
    }

    /// Restore a peer's snapshot against this client's verified opening game.
    /// Recover code only from that game, even if a save names other programs.
    pub fn restore_room(
        &self,
        bytes: &[u8],
        catalogue: Arc<TileCatalogue>,
    ) -> Result<Self, SaveError> {
        self.check_regular(true)?;
        self.restore_matching(bytes, catalogue, true)?
            .check_pending()
    }

    /// Load a snapshot with the map, rules, programs and seats already
    /// bound to this game. Neither a save nor a seek point selects code.
    pub fn restore_snapshot(&self, bytes: &[u8]) -> Result<Self, SaveError> {
        self.restore_before_journal(bytes)?.check_pending()
    }

    fn restore_before_journal(&self, bytes: &[u8]) -> Result<Self, SaveError> {
        let catalogue = self
            .world
            .catalogue
            .clone()
            .ok_or_else(|| SaveError::Format("missing map catalogue".into()))?;
        let network = self.replay.setup.skirmish.network;
        if network {
            self.check_regular(true)?;
        }
        self.restore_matching(bytes, catalogue, network)
    }

    /// Attach exactly the recorded prefix to a compact checkpoint. Orders
    /// accepted before a save can already be pending on the restored tick.
    // nocite: design #631 GMCP envelope decoding offsets and bounds
    pub fn restore_checkpoint(
        &self,
        bytes: &[u8],
        journal: &Replay,
        count: usize,
    ) -> Result<Self, SaveError> {
        if self.replay.mission.is_some() {
            return self.restore_mission_checkpoint(bytes, journal, count);
        }
        let mut game = self.restore_before_journal(bytes)?;
        let r = &mut game.replay;
        let t = r.ticks;
        if !r.orders.is_empty()
            || r.mission.is_some()
            || journal.mission.is_some()
            || r.version != journal.version
            || r.setup != journal.setup
            || r.mod_options != journal.mod_options
            || r.map != journal.map
            || r.rules_hash != journal.rules_hash
            || t != tick::ticks_run(&game.world)
            || t > journal.ticks
            || count > journal.orders.len()
            || count > 0 && journal.orders[count - 1].0 > t
            || journal.orders.get(count).is_some_and(|o| o.0 < t)
        {
            return Err(SaveError::Format("checkpoint and journal differ".into()));
        }
        r.orders.extend_from_slice(&journal.orders[..count]);
        game.check_pending()
    }

    // nocite: design #631 R5 P2 private GMCP checkpoint restore with prefix reattachment and hash check
    fn restore_mission_checkpoint(
        &self,
        bytes: &[u8],
        journal: &Replay,
        count: usize,
    ) -> Result<Self, SaveError> {
        if self.has_unbound_named_ai() {
            return Err(SaveError::Format(
                "named mod AI seat has no program bound".into(),
            ));
        }
        let catalogue = self
            .world
            .catalogue
            .clone()
            .ok_or_else(|| SaveError::Format("missing map catalogue".into()))?;
        let network = self.replay.setup.skirmish.network;
        if network {
            self.check_regular(true)?;
        }
        if bytes.len() < MISSION_CHECKPOINT_HEADER_LEN || bytes[..4] != MISSION_CHECKPOINT_MAGIC {
            return Err(SaveError::Format(
                "invalid compact mission checkpoint header".into(),
            ));
        }
        if bytes[4] != MISSION_CHECKPOINT_VERSION {
            return Err(SaveError::Format(format!(
                "unsupported compact mission checkpoint version {}",
                bytes[4]
            )));
        }
        let prefix_count =
            u64::from_le_bytes(bytes[5..13].try_into().expect("fixed 8-byte prefix count"));
        if prefix_count > MAX_MISSION_CHECKPOINT_PREFIX
            || u64::try_from(count).ok() != Some(prefix_count)
        {
            return Err(SaveError::Format(
                "compact mission checkpoint prefix count mismatch".into(),
            ));
        }
        let expected_hash: [u8; 32] = bytes[13..45].try_into().expect("fixed 32-byte state hash");
        let body_len =
            u32::from_le_bytes(bytes[45..49].try_into().expect("fixed 4-byte body length"))
                as usize;
        if body_len > MAX_MISSION_CHECKPOINT_BODY_BYTES
            || bytes.len() != MISSION_CHECKPOINT_HEADER_LEN.saturating_add(body_len)
        {
            return Err(SaveError::Format(
                "compact mission checkpoint length mismatch".into(),
            ));
        }
        let body = &bytes[MISSION_CHECKPOINT_HEADER_LEN..];
        let (cp, script_tail): (MissionCheckpointBody<'_>, _) =
            postcard::take_from_bytes(body).map_err(|e| SaveError::Format(e.to_string()))?;
        if script_tail.is_empty() {
            return Err(SaveError::Format(
                "compact mission checkpoint missing controller state".into(),
            ));
        }
        cp.mission.validate().map_err(SaveError::Format)?;

        let t = cp.ticks;
        if cp.replay_version != self.replay.version
            || cp.replay_version != journal.version
            || cp.setup != self.replay.setup
            || cp.setup != journal.setup
            || cp.mod_options != self.replay.mod_options
            || cp.mod_options != journal.mod_options
            || Some(&cp.mission) != self.replay.mission.as_ref()
            || Some(&cp.mission) != journal.mission.as_ref()
            || cp.map != self.replay.map
            || cp.map != journal.map
            || cp.rules_hash != self.replay.rules_hash
            || cp.rules_hash != journal.rules_hash
            || t < 0
            || t > journal.ticks
            || count > journal.orders.len()
            || count > 0 && journal.orders[count - 1].0 > t
            || journal.orders.get(count).is_some_and(|o| o.0 < t)
            || !journal.orders[..count].is_sorted_by_key(|o| o.0)
            || journal.orders[..count].first().is_some_and(|o| o.0 < 0)
        {
            return Err(SaveError::Format(
                "compact mission checkpoint and journal differ".into(),
            ));
        }

        let replay = Replay {
            version: cp.replay_version,
            rules_hash: cp.rules_hash,
            map: cp.map,
            setup: cp.setup,
            orders: journal.orders[..count].to_vec(),
            ticks: cp.ticks,
            mod_options: cp.mod_options,
            mission: Some(cp.mission),
        };
        let saved = SavedGame {
            version: if cp.has_ext {
                SCRIPTED_EXT_FORMAT
            } else {
                SCRIPTED_FORMAT
            },
            world: cp.world,
            seats: cp.seats,
            replay,
        };
        let scripts = self.gameplay.as_ref().map_or(&[][..], |s| s.programs());
        let game = Self::load_selected(
            (saved, script_tail),
            self.world.rules_arc(),
            catalogue,
            LuaSupply::FromSeats(&self.seats),
            scripts,
            network,
        )?;
        let roster = |seat: &Seat| (seat.house(), seat.choice());
        if game.replay.ticks != tick::ticks_run(&game.world)
            || game
                .seats
                .iter()
                .map(roster)
                .ne(self.seats.iter().map(roster))
        {
            return Err(SaveError::Format(
                "compact mission checkpoint inputs differ".into(),
            ));
        }
        let game = game.check_pending()?;
        let actual_hash = game.hash_bytes_with(&save::state_hash(&game.world));
        if actual_hash != expected_hash {
            return Err(SaveError::Format(
                "compact mission checkpoint state hash mismatch after prefix attachment".into(),
            ));
        }
        Ok(game)
    }

    fn restore_matching(
        &self,
        bytes: &[u8],
        catalogue: Arc<TileCatalogue>,
        network: bool,
    ) -> Result<Self, SaveError> {
        if self.has_unbound_named_ai() {
            return Err(SaveError::Format(
                "named mod AI seat has no program bound".into(),
            ));
        }
        let scripts = self.gameplay.as_ref().map_or(&[][..], |s| s.programs());
        let game = Self::load_selected(
            SavedGame::decode(bytes)?,
            self.world.rules_arc(),
            catalogue,
            LuaSupply::FromSeats(&self.seats),
            scripts,
            network,
        )?;
        let roster = |seat: &Seat| (seat.house(), seat.choice());
        if game.replay.version != self.replay.version
            || game.replay.ticks != tick::ticks_run(&game.world)
            || game.replay.setup != self.replay.setup
            || game.replay.mod_options != self.replay.mod_options
            || game.replay.mission != self.replay.mission
            || game.replay.map != self.replay.map
            || game.replay.rules_hash != self.replay.rules_hash
            || game
                .seats
                .iter()
                .map(roster)
                .ne(self.seats.iter().map(roster))
        {
            return Err(SaveError::Format("room snapshot inputs differ".into()));
        }
        Ok(game)
    }

    fn load_selected(
        (s, tail): (SavedGame<'_>, &[u8]),
        rules: Arc<SimRules>,
        catalogue: Arc<TileCatalogue>,
        lua_supply: LuaSupply<'_>,
        scripts: &[gameplay::Program],
        network: bool,
    ) -> Result<Self, SaveError> {
        let gameplay = match s.version {
            GAME_FORMAT_VERSION if scripts.is_empty() => None,
            SCRIPTED_FORMAT | SCRIPTED_EXT_FORMAT if !scripts.is_empty() => {
                let has_ext = s.version == SCRIPTED_EXT_FORMAT;
                Some(Box::new(Scripts::restore(
                    scripts,
                    tail,
                    s.replay.ticks,
                    has_ext,
                )?))
            }
            _ => {
                return Err(SaveError::Format(
                    "expected the original gameplay scripts and save data".into(),
                ));
            }
        };
        let mut world = save::load(s.world, rules, catalogue)?;
        // Check the independently recorded setup. A world with its active
        // flag and both progress sections stripped would otherwise pass
        // the world's own consistency checks.
        let actions = Self::actions_enabled(world.rules(), &s.replay.setup);
        if actions != world.mod_actions.is_some() {
            return Err(SaveError::Format(
                "mod actions disagree with the replay setup".into(),
            ));
        }
        check_action_listener(
            glasnost_sim::mod_actions::definitions(&world),
            gameplay
                .as_deref()
                .is_some_and(Scripts::subscribes_mod_action),
        )?;
        // Validate mission binding against gameplay scripts before checking world extensions.
        let mission_meta = match (&s.replay.mission, &gameplay) {
            (Some(key), Some(scripts)) => {
                key.validate().map_err(SaveError::Format)?;
                let Some(meta) = scripts.mission_meta() else {
                    return Err(SaveError::Format(
                        "mission save requires a mission-bound controller".into(),
                    ));
                };
                if meta.key != *key {
                    return Err(SaveError::Format(
                        "mission save key disagrees with bound controller".into(),
                    ));
                }
                Some(meta.clone())
            }
            (Some(_), None) => {
                return Err(SaveError::Format(
                    "mission save requires its mission-bound controller".into(),
                ));
            }
            (None, Some(scripts)) if scripts.mission_meta().is_some() => {
                return Err(SaveError::Format(
                    "non-mission save cannot load with a mission-bound controller".into(),
                ));
            }
            (None, _) => None,
        };
        if let Some(ref meta) = mission_meta {
            Self::validate_mission_roster(&world, &s.replay.setup, meta)?;
            if active_ai_seats(&world, &s.replay.setup)
                .any(|(_, choice)| crate::scripts::known(choice) != choice)
            {
                return Err(SaveError::Format(
                    "mission save contains unknown AI script id".into(),
                ));
            }
            if world.econ.end.finished {
                let Some(outcome) = victory::outcome(&world) else {
                    return Err(SaveError::Format(
                        "finished mission save lacks outcome".into(),
                    ));
                };
                if outcome
                    .results
                    .iter()
                    .any(|&(h, _)| glasnost_sim::econ::stats::of(&world, h).shown.is_none())
                {
                    return Err(SaveError::Format(
                        "finished mission save lacks finalized scores".into(),
                    ));
                }
            } else if (0..world.houses.len()).any(|i| {
                world.houses[i].role == HouseRole::Player
                    && glasnost_sim::econ::stats::of(&world, HouseId(i as u8))
                        .shown
                        .is_some()
            }) {
                return Err(SaveError::Format(
                    "non-terminal mission save cannot hold finalized scores".into(),
                ));
            }
        }
        // Validate the saved extension and restore the program-derived ID reservation.
        let is_mission = mission_meta.is_some();
        match &gameplay {
            None => {
                if world.gameplay_ext.as_ref().is_some_and(|g| !g.is_empty()) {
                    return Err(SaveError::Format(
                        "unexpected gameplay extension in non-scripted save".into(),
                    ));
                }
                if world.mod_hud.is_some() {
                    return Err(SaveError::Format(
                        "unexpected mod HUD state in non-scripted save".into(),
                    ));
                }
            }
            Some(scripts) => {
                if !scripts.has_v2() && world.gameplay_ext.as_ref().is_some_and(|g| !g.is_empty()) {
                    return Err(SaveError::Format(
                        "unexpected gameplay extension in v1-only scripted save".into(),
                    ));
                }
                Self::reserve_gameplay_ids(&mut world, scripts)?;
                if world.override_victory() != scripts.override_victory() {
                    return Err(SaveError::Format(
                        "gameplay victory override disagrees with saved world".into(),
                    ));
                }
                if !scripts.any_v2_could_commit(s.replay.ticks)
                    && world.gameplay_ext.as_ref().is_some_and(|g| {
                        (!is_mission && g.object_cap)
                            || !g.power_offsets.is_empty()
                            || !g.tags.is_empty()
                            || !g.defeated_locked.is_empty()
                    })
                {
                    return Err(SaveError::Format(
                        "unexpected gameplay world state before any v2 script could commit".into(),
                    ));
                }
                if is_mission && !world.gameplay_ext.as_ref().is_some_and(|g| g.object_cap) {
                    return Err(SaveError::Format(
                        "mission save is missing opening object cap".into(),
                    ));
                }
                if scripts.has_hud() != world.mod_hud.is_some() {
                    return Err(SaveError::Format(
                        "mod HUD presence disagrees with gameplay scripts".into(),
                    ));
                }
                if let Some(hud) = world.mod_hud.as_deref() {
                    if hud.eligible_mask != scripts.hud_eligible_mask()
                        || hud.active_mask != scripts.hud_active_mask()
                        || hud.subscriber_mask != scripts.hud_subscriber_mask()
                    {
                        return Err(SaveError::Format(
                            "mod HUD publisher masks disagree with gameplay scripts".into(),
                        ));
                    }
                    if !scripts.any_hud_could_commit(s.replay.ticks)
                        && (!hud.records.is_empty() || hud.last_offer_id != 0)
                    {
                        return Err(SaveError::Format(
                            "unexpected mod HUD state before any HUD script could commit".into(),
                        ));
                    }
                    if !scripts.any_hud_choice_could_commit(s.replay.ticks)
                        && hud.last_offer_id != 0
                    {
                        return Err(SaveError::Format(
                            "unexpected mod HUD choice counter before any subscribed HUD script could commit"
                                .into(),
                        ));
                    }
                    for i in 0..scripts.len() {
                        if !scripts.publisher_could_commit(i, s.replay.ticks)
                            && hud.records.keys().any(|k| usize::from(k.publisher) == i)
                        {
                            return Err(SaveError::Format(
                                "unexpected mod HUD records for a script that could not have committed"
                                    .into(),
                            ));
                        }
                    }
                }
                if let Some(ref meta) = mission_meta {
                    let hud_rules = meta.hud_rules();
                    glasnost_sim::mod_hud::validate_mission_rules(&world, &hud_rules)
                        .map_err(SaveError::Format)?;
                } else if glasnost_sim::mod_hud::has_transmission(&world) {
                    return Err(SaveError::Format(
                        "unexpected mission transmission in non-mission save".into(),
                    ));
                }
            }
        }
        // Start and the timer phase follow the simulation's completed ticks.
        // The script states above were validated against the replay's count.
        if (gameplay.is_some() || actions || !s.replay.mod_options.is_empty())
            && s.replay.ticks != tick::ticks_run(&world)
        {
            return Err(SaveError::Format(
                "replay and saved world disagree on completed ticks".into(),
            ));
        }
        // Options may describe a generated map even in sandbox or Deathmatch.
        // Neither mode grants permission to run custom Lua. Deathmatch adds
        // commander state to the mode in play, so compare its kind only.
        if !s.replay.mod_options.is_empty() {
            let setup = &s.replay.setup;
            if setup.skirmish.network != network
                || world.econ.settings.network != network
                || setup.sandbox == world.econ.end.active
                || std::mem::discriminant(&setup.skirmish.mode)
                    != std::mem::discriminant(&world.econ.settings.mode)
            {
                return Err(SaveError::Format("mod option game setup mismatch".into()));
            }
        }
        for seat in &s.seats {
            // ai_state_bytes uses the declared choice to preserve the
            // original default-only hash. It must match what will run.
            if !seat.script().matches_id(seat.choice().script) {
                return Err(SaveError::Format(
                    "AI seat choice and script state disagree".into(),
                ));
            }
            if usize::from(seat.house().0) >= world.houses.len() {
                return Err(SaveError::Format(format!(
                    "AI seat has house {} the game lacks",
                    seat.house().0
                )));
            }
        }
        let mission_surrender = mission_meta.as_ref().map(|meta| {
            MissionSurrenderTracker::rebuild(&meta.key, meta.human_count, &s.replay.orders)
        });
        let mut game = Self {
            world,
            seats: s.seats,
            replay: s.replay,
            options_locked: true,
            gameplay,
            mission_surrender,
        };
        for seat in &mut game.seats {
            seat.reset_unbound_named();
        }
        let has_mod_ai = game.has_unbound_named_ai();
        if network || lua_supply.has_custom() || has_mod_ai || game.gameplay.is_some() || actions {
            game.check_regular(network)?;
        }
        for seat in &mut game.seats {
            let house = seat.house();
            let script = seat.choice().script;
            let is_named = crate::scripts::mod_ai_index(script).is_some();
            let Some(l) = seat.lua_mut() else {
                continue;
            };
            let program = match lua_supply {
                LuaSupply::Explicit { default, named } => {
                    if let Some(idx) = crate::scripts::mod_ai_index(script) {
                        let p = named.get(idx).ok_or_else(|| {
                            SaveError::Format(format!("missing named Lua AI #{}", idx + 1))
                        })?;
                        Some(p)
                    } else {
                        default
                    }
                }
                LuaSupply::FromSeats(seats) => {
                    let matched = seats
                        .iter()
                        .find(|s| {
                            s.house() == house
                                && s.choice().script == script
                                && !s.is_unbound_named()
                        })
                        .and_then(|s| match s.script() {
                            ScriptState::Lua(lua) => Some(lua.program()),
                            _ => None,
                        })
                        .ok_or_else(|| SaveError::Format("room snapshot inputs differ".into()))?;
                    Some(matched)
                }
            };
            l.restore(program, &game.world)
                .map_err(|e| SaveError::Format(e.to_string()))?;
            if is_named {
                seat.mark_named_bound();
            }
        }
        if !game.inputs_match() {
            return Err(SaveError::Format(
                "saved mod options or Lua inputs do not match".into(),
            ));
        }
        Ok(game)
    }

    /// Replays a game from its replay up to its last tick, calling `each`
    /// after every tick: the person's orders as recorded, the AI anew. A
    /// rerun that ends sooner than the replay's recorded length (S-0414)
    /// stops at its final tick, so `each` is called once per tick run; the
    /// caller tells the two apart by the returned game's
    /// [`Replay::ticks`] or its hash. `each` sees the effects of the tick
    /// just run (`World::effects`), which are cleared after it.
    pub fn run_replay(
        replay: &Replay,
        rules: Arc<SimRules>,
        map: &Map,
        catalogue: Arc<TileCatalogue>,
        each: impl FnMut(&Game),
    ) -> Result<Self, SaveError> {
        Self::run_replay_with_lua(replay, rules, map, catalogue, None, each)
    }

    /// As [`Game::run_replay`], verifying the exact strategy and map
    /// summary before the first decision.
    pub fn run_replay_with_lua(
        replay: &Replay,
        rules: Arc<SimRules>,
        map: &Map,
        catalogue: Arc<TileCatalogue>,
        program: Option<&Program>,
        each: impl FnMut(&Game),
    ) -> Result<Self, SaveError> {
        Self::run_replay_with_scripts(replay, rules, map, catalogue, program, &[], each)
    }

    /// Replay with the same locally supplied programs, verifying identity
    /// before running the first tick. Replays never choose programs.
    pub fn run_replay_with_scripts(
        replay: &Replay,
        rules: Arc<SimRules>,
        map: &Map,
        catalogue: Arc<TileCatalogue>,
        program: Option<&Program>,
        scripts: &[gameplay::Program],
        each: impl FnMut(&Game),
    ) -> Result<Self, SaveError> {
        Self::run_replay_with_all_scripts(
            replay,
            rules,
            map,
            catalogue,
            program,
            &[],
            scripts,
            each,
        )
    }

    /// Replay with the same locally supplied default AI strategy, indexed
    /// named mod AI strategies (`MOD_ID_BASE + i`), and gameplay programs,
    /// verifying identity before running the first tick.
    #[allow(clippy::too_many_arguments)]
    pub fn run_replay_with_all_scripts(
        replay: &Replay,
        rules: Arc<SimRules>,
        map: &Map,
        catalogue: Arc<TileCatalogue>,
        program: Option<&Program>,
        named_ais: &[Program],
        scripts: &[gameplay::Program],
        mut each: impl FnMut(&Game),
    ) -> Result<Self, SaveError> {
        if replay.version != save::FORMAT_VERSION {
            return Err(SaveError::Format(format!(
                "replay format version {}",
                replay.version
            )));
        }
        let base = replay
            .rules_hash
            .rsplit_once(gameplay::REPLAY_TAG)
            .map_or(replay.rules_hash.as_str(), |(id, _)| id);
        let base = base.rsplit_once(MISSION_TAG).map_or(base, |(id, _)| id);
        let base = base.rsplit_once(OPTIONS_TAG).map_or(base, |(id, _)| id);
        let base_matches = replay.rules_hash == rules.hash
            || base == rules.hash
            || base
                .rsplit_once(":lua:")
                .is_some_and(|(base, _)| base == rules.hash)
            || base
                .rsplit_once(":luas:")
                .is_some_and(|(base, _)| base == rules.hash);
        if !base_matches {
            return Err(SaveError::RulesMismatch {
                saved: replay.rules_hash.clone(),
                given: rules.hash.clone(),
            });
        }
        if replay.mission.is_some() {
            return Err(SaveError::Format(
                "mission replay requires Game::run_mission_replay with verified opening".into(),
            ));
        }
        let mut g = Self::new(rules, map, &replay.map, catalogue, replay.setup.clone())
            .map_err(SaveError::Load)?;
        g.set_mod_options(replay.mod_options.clone())?;
        let has_named_seat = g
            .seats
            .iter()
            .any(|s| crate::scripts::mod_ai_index(s.choice().script).is_some());
        if replay.setup.skirmish.network {
            if program.is_some() || !named_ais.is_empty() || has_named_seat || !scripts.is_empty() {
                g.install_room_scripts_with_named(program, named_ais, scripts)?;
            }
        } else {
            if program.is_some() || !named_ais.is_empty() || has_named_seat {
                g.set_lua_programs(program, named_ais)?;
            }
            if !scripts.is_empty() {
                g.set_gameplay_scripts(scripts)?;
            }
        }
        g.validate_action_scripts()?;
        if g.replay.mod_options != replay.mod_options || g.replay.rules_hash != replay.rules_hash {
            return Err(SaveError::Format(
                "mod options, Lua strategy, gameplay scripts or map preview mismatch".into(),
            ));
        }
        // spec: S-0201 claim 1 and S-0414 claim 8 (the final tick leaves the tick number at itself: count the ticks run; no tick runs after it, #463)
        while tick::ticks_run(&g.world) < replay.ticks && g.outcome().is_none() {
            g.issue_recorded(replay);
            g.step();
            each(&g);
            // design: own AI (#464), as `Replay::run_on` (#398): the tick's
            // effects (presentation only, neither saved nor hashed) reach
            // `each` once and are then dropped
            g.world.effects.clear();
        }
        // A save between issue and step has a final, unexecuted batch.
        // Leave it pending so the next step applies it exactly once.
        if g.world.mod_actions.is_some()
            && !g.world.econ.end.finished
            && g.world.tick == replay.ticks
        {
            g.issue_recorded(replay);
        }
        Ok(g)
    }

    /// Strictly replay a campaign mission from its verified opening, key,
    /// AI strategies, and mission-bound controller (`#631` R2).
    ///
    /// Rejects skipped, refused, or extra orders, early terminal outcomes,
    /// non-advancing ticks, and any mismatch against the recorded journal.
    #[allow(clippy::too_many_arguments)]
    pub fn run_mission_replay(
        replay: &Replay,
        rules: Arc<SimRules>,
        map: &Map,
        catalogue: Arc<TileCatalogue>,
        key: MissionKey,
        opening: &MissionOpening,
        default_ai: Option<&Program>,
        named_ais: &[Program],
        controller: &gameplay::Program,
        mut each: impl FnMut(&Game),
    ) -> Result<Self, SaveError> {
        if replay.version != save::FORMAT_VERSION {
            return Err(SaveError::Format(format!(
                "replay format version {}",
                replay.version
            )));
        }
        let base = replay
            .rules_hash
            .rsplit_once(gameplay::REPLAY_TAG)
            .map_or(replay.rules_hash.as_str(), |(id, _)| id);
        let base = base.rsplit_once(MISSION_TAG).map_or(base, |(id, _)| id);
        let base = base.rsplit_once(OPTIONS_TAG).map_or(base, |(id, _)| id);
        let base_matches = replay.rules_hash == rules.hash
            || base == rules.hash
            || base
                .rsplit_once(":lua:")
                .is_some_and(|(base, _)| base == rules.hash)
            || base
                .rsplit_once(":luas:")
                .is_some_and(|(base, _)| base == rules.hash);
        if !base_matches {
            return Err(SaveError::RulesMismatch {
                saved: replay.rules_hash.clone(),
                given: rules.hash.clone(),
            });
        }
        if replay.mission.as_ref() != Some(&key) {
            return Err(SaveError::Format(
                "replay mission key disagrees with verified launch mission".into(),
            ));
        }
        if replay.ticks < 0
            || replay.orders.first().is_some_and(|o| o.0 < 0)
            || replay.orders.last().is_some_and(|o| o.0 > replay.ticks)
            || !replay.orders.is_sorted_by_key(|o| o.0)
            || replay
                .orders
                .iter()
                .any(|(_, _, order)| matches!(order, Order::Routed(_)))
        {
            return Err(SaveError::Format(
                "mission replay order timeline is malformed".into(),
            ));
        }
        let mut g = Self::new_mission(
            rules,
            map,
            &replay.map,
            catalogue,
            replay.setup.clone(),
            key,
            opening,
            replay.mod_options.clone(),
            default_ai,
            named_ais,
            controller,
        )?;
        if g.replay.mod_options != replay.mod_options
            || g.replay.mission != replay.mission
            || g.replay.rules_hash != replay.rules_hash
        {
            return Err(SaveError::Format(
                "mission replay identity disagrees with verified inputs".into(),
            ));
        }
        if replay.orders.iter().any(|(_, h, _)| {
            !g.world
                .houses
                .get(usize::from(h.0))
                .is_some_and(|house| house.role == HouseRole::Player)
        }) {
            return Err(SaveError::Format(
                "mission replay contains order for non-player house".into(),
            ));
        }

        let mut next_order: usize = 0;
        while tick::ticks_run(&g.world) < replay.ticks {
            if g.outcome().is_some() {
                return Err(SaveError::Format(
                    "mission replay ended before recorded tick count".into(),
                ));
            }
            let tick = g.world.tick;
            let before = tick::ticks_run(&g.world);
            while let Some((t, h, order)) = replay.orders.get(next_order) {
                if *t < tick {
                    return Err(SaveError::Format(
                        "mission replay skipped a recorded order".into(),
                    ));
                }
                if *t > tick {
                    break;
                }
                if !g.issue(*h, order.clone()) {
                    return Err(SaveError::Format(format!(
                        "mission replay order #{next_order} at tick {tick} was refused"
                    )));
                }
                next_order += 1;
            }
            g.step();
            if tick::ticks_run(&g.world) <= before {
                return Err(SaveError::Format(
                    "mission replay failed to advance simulation tick".into(),
                ));
            }
            each(&g);
            g.world.effects.clear();
        }
        if !g.world.econ.end.finished && g.world.tick == replay.ticks {
            while let Some((t, h, order)) = replay.orders.get(next_order) {
                if *t != g.world.tick {
                    break;
                }
                if !g.issue(*h, order.clone()) {
                    return Err(SaveError::Format(format!(
                        "mission replay boundary order #{next_order} at tick {} was refused",
                        g.world.tick
                    )));
                }
                next_order += 1;
            }
        }
        if next_order != replay.orders.len() {
            return Err(SaveError::Format(
                "mission replay has unconsumed trailing orders".into(),
            ));
        }
        if g.replay != *replay {
            return Err(SaveError::Format(
                "replayed mission journal differs from recorded replay".into(),
            ));
        }
        Ok(g)
    }

    /// Issues the orders `replay` recorded for the current tick.
    fn issue_recorded(&mut self, replay: &Replay) {
        let tick = self.world.tick;
        let from = replay.orders.partition_point(|o| o.0 < tick);
        for (t, h, o) in &replay.orders[from..] {
            if *t != tick {
                break;
            }
            self.issue(*h, o.clone());
        }
    }
}

#[cfg(test)]
mod mod_options_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture;

    /// #565's cost: a checkpoint's hash and save as two calls (before) and
    /// as one (after), on the m7b skirmish after 3000 ticks. A release
    /// probe, ignored by default; run with
    /// `cargo test --release -p glasnost-ai --lib pa2_cost_checkpoint -- --ignored --nocapture`.
    #[test]
    #[ignore = "a timing probe for #565; run it in release by hand"]
    // A local timing probe: reads the host clock and prints, outside the simulation.
    #[allow(
        clippy::disallowed_types,
        clippy::disallowed_methods,
        clippy::disallowed_macros
    )]
    fn pa2_cost_checkpoint() {
        let map = crate::fixture_m7b::map();
        let mut g = Game::new(
            crate::fixture_m7b::rules(),
            &map,
            crate::fixture_m7b::MAP_NAME,
            fixture::catalogue(),
            crate::fixture_m7b::setup(11),
        )
        .expect("the skirmish loads");
        // nocite: our own probe's numbers
        for _ in 0..3000 {
            g.step();
        }
        let (mut two, mut one) = (std::time::Duration::MAX, std::time::Duration::MAX);
        for _ in 0..9 {
            let t = std::time::Instant::now();
            let a = (g.save(), g.state_hash());
            two = two.min(t.elapsed());
            let t = std::time::Instant::now();
            let b = g.save_and_state_hash();
            one = one.min(t.elapsed());
            assert_eq!(a, b);
        }
        let (bytes, _) = g.save_and_state_hash();
        println!(
            "pa2_cost checkpoint: save {} bytes, capacity {}: two calls {two:?}, one {one:?} (best of 9)",
            bytes.len(),
            bytes.capacity()
        );
    }

    #[test]
    fn checkpoint_reservation_fits_synthetic_saves() {
        use crate::fixture_m7b;
        let mut games = [
            Game::new(
                fixture::rules(),
                &fixture::map(),
                "synthetic",
                fixture::catalogue(),
                fixture::setup(5),
            )
            .unwrap(),
            Game::new(
                fixture_m7b::rules(),
                &fixture_m7b::map(),
                fixture_m7b::MAP_NAME,
                fixture::catalogue(),
                fixture_m7b::setup(11),
            )
            .unwrap(),
        ];
        for g in &mut games {
            // nocite: synthetic checkpoints with sparse and populated maps
            for steps in [0, 150, 750, 2100] {
                for _ in 0..steps {
                    g.step();
                }
                let (bytes, hash) = g.save_and_state_hash();
                assert_eq!(bytes, g.save());
                assert_eq!(hash, g.state_hash());
                // Trimming must not hide growth on these ordinary saves.
                let hint = g.world_save_hint();
                let header = postcard::to_allocvec(&(GAME_FORMAT_VERSION, hint as u64)).unwrap();
                let reserved = header.len() + hint + SAVE_ROOM;
                assert!(
                    (bytes.len()..=bytes.len() + SAVE_ROOM).contains(&reserved),
                    "tick {} reserved {reserved} bytes for a {} byte save",
                    g.world.tick,
                    bytes.len()
                );
                assert_eq!(bytes.capacity(), reserved);
            }
        }
    }

    #[test]
    fn seek_points_share_one_journal_including_orders_on_the_saved_tick() {
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .unwrap();
        let initial_size = g.checkpoint().len();
        // nocite: synthetic, long journal with no world growth
        for _ in 0..50_000 {
            g.replay.record(g.world.tick, HouseId(0), Order::Cheer);
        }
        assert_eq!(g.checkpoint().len(), initial_size);
        assert!(g.save().len() > initial_size + g.replay.orders.len());
        g.replay.orders.clear();
        // spec: S-0213 claim 1 (no orders during the opening block)
        while orders::blocked(&g.world) {
            g.step();
        }
        assert!(g.issue(HouseId(0), Order::Cheer));
        let frame = g.checkpoint();
        let full = g.save();
        let count = g.replay.orders.len();
        assert!(g.issue(HouseId(1), Order::Cheer));
        g.step();
        assert!(g.restore_checkpoint(&frame, &g.replay, usize::MAX).is_err());
        let mut back = g.restore_checkpoint(&frame, &g.replay, count).unwrap();
        assert_eq!(back.save(), full);
        assert!(back.issue(HouseId(1), Order::Cheer));
        back.step();
        assert_eq!(g.state_hash(), back.state_hash());
        assert_eq!(g.replay, back.replay);
        assert!(g.restore_checkpoint(&g.checkpoint(), &g.replay, 0).is_err());
    }

    #[test]
    fn checkpoint_with_non_default_seats_and_large_replay_loads_identically() {
        use glasnost_sim::world::{AiDifficulty, AiSeat};
        let mut setup = fixture::setup(5);
        setup.ai = vec![AiSeat {
            difficulty: AiDifficulty::Easy,
            ..AiSeat::DEFAULT
        }];
        // Make the replay's map label alone exceed the writer's allowance.
        let name = "synthetic".repeat(SAVE_ROOM / 4); // nocite: synthetic save data
        let g = Game::new(
            fixture::rules(),
            &fixture::map(),
            &name,
            fixture::catalogue(),
            setup,
        )
        .unwrap();
        assert!(g.seats().iter().any(|s| !s.choice().is_default()));
        let (bytes, hash) = g.save_and_state_hash();
        assert_eq!(bytes, g.save());
        assert_eq!(hash, g.state_hash());
        // Force a reservation just short of the final length, even after
        // allowing for the largest header. Growing it can double capacity.
        let hint = bytes.len() - SAVE_ROOM - 16; // nocite: maximum save header
        let (grown, grown_hash) = g.save_and_state_hash_with_hint(hint);
        assert_eq!(grown, bytes);
        assert_eq!(grown_hash, hash);
        assert!(grown.capacity() - grown.len() <= SAVE_ROOM);
        assert!(bytes.capacity() - bytes.len() <= SAVE_ROOM);
        let back = Game::load(&bytes, fixture::rules(), fixture::catalogue()).unwrap();
        assert_eq!(back.state_hash(), hash);
        assert_eq!(back.save(), bytes);
    }

    /// #565: one serialization gives the bytes and the hash the two calls
    /// give, through a game. Only the world state after the save header
    /// contributes to the world's hash.
    #[test]
    fn save_and_state_hash_match_the_two_calls() {
        let map = fixture::map();
        let mut g = Game::new(
            fixture::rules(),
            &map,
            "synthetic",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .expect("the skirmish loads");
        // nocite: test data of our own (checkpoints along a game)
        for _ in 0..6 {
            for _ in 0..150 {
                g.step();
            }
            let (bytes, hash) = g.save_and_state_hash();
            assert_eq!(bytes, g.save(), "tick {}", g.world.tick);
            assert_eq!(hash, g.state_hash(), "tick {}", g.world.tick);
            let world = save::save(&g.world);
            let head =
                postcard::to_allocvec(&(save::FORMAT_VERSION, g.world.rules().hash.as_str()))
                    .unwrap();
            let state = world.strip_prefix(head.as_slice()).expect("the head");
            assert_eq!(hex(&Sha256::digest(state)), save::state_hash(&g.world));
        }
        // Exercise all three predicted outer-header length branches (<, ==, >).
        let expected = (g.save(), g.state_hash());
        for hint in [0usize, 10, 100_000, 10_000_000] {
            assert_eq!(
                g.save_and_state_hash_with_hint(hint),
                expected,
                "hint {hint}"
            );
        }
    }

    /// The save written before #131: the world's bytes as a `Vec<u8>`.
    #[derive(Serialize)]
    struct OldRef<'a> {
        version: u32,
        world: Vec<u8>,
        seats: &'a [Seat],
        replay: &'a Replay,
    }

    /// The cheaper save writes the same bytes as the old one, and they load.
    #[test]
    fn save_bytes_unchanged_by_the_byte_form() {
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic-skirmish",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .expect("the synthetic skirmish loads");
        for _ in 0..200 {
            g.step();
        }
        let old = postcard::to_allocvec(&OldRef {
            version: GAME_FORMAT_VERSION,
            world: save::save(&g.world),
            seats: &g.seats,
            replay: &g.replay,
        })
        .expect("the game serializes");
        let new = g.save();
        assert!(old == new, "the save's bytes changed");
        let back = Game::load(&new, fixture::rules(), fixture::catalogue()).expect("it loads");
        assert_eq!(back.state_hash(), g.state_hash());
    }

    /// Ordered pending orders at every tick and across a save/load midway.
    /// Expected digests come from running these synthetic pairs on 738bf3feb.
    // spec: S-0213 claims 1 and 2 (pending order and limit)
    #[test]
    fn every_script_and_difficulty_preserves_tick_orders_across_a_checkpoint() {
        use crate::fixture_m7b as kit;
        use glasnost_sim::world::{AiDifficulty, AiSeat};

        let map = kit::map();
        let rules = kit::rules();
        let pairs = [
            (AiSeat::DEFAULT_SCRIPT, crate::siege::ID),
            (crate::vanguard::ID, crate::raptor::ID),
        ];
        let expected = [
            [
                "e0aa1db18a673e3b8a323d9f95ffb00d2903d1373c250bb9245a59b1b7598866",
                "ae0b9488bedaead9df8fca09130e7edaeaba5383e5558d81d2433b27f55f806b",
                "ae0b9488bedaead9df8fca09130e7edaeaba5383e5558d81d2433b27f55f806b",
            ],
            [
                "624bdc59d8bc1a7ea69ac3237edff0449fe21da477e7350d201809c2124e0016",
                "5fac6998f70136e5bd09cd3ed3074a189853004c3f50f9030ac3be4bb1b1818a",
                "5fac6998f70136e5bd09cd3ed3074a189853004c3f50f9030ac3be4bb1b1818a",
            ],
        ];
        for (pair, (a, b)) in pairs.into_iter().enumerate() {
            for (level, difficulty) in AiDifficulty::ALL.into_iter().enumerate() {
                let mut setup = kit::setup(11);
                setup.ai = vec![
                    AiSeat {
                        script: a,
                        difficulty,
                    },
                    AiSeat {
                        script: b,
                        difficulty,
                    },
                ];
                let mut g = Game::new(
                    Arc::clone(&rules),
                    &map,
                    kit::MAP_NAME,
                    fixture::catalogue(),
                    setup,
                )
                .unwrap();
                let mut trace = Sha256::new();
                let mut count = 0;
                for t in 0..96 {
                    if t == 47 {
                        let previous = g.state_hash();
                        g = Game::load(&g.save(), Arc::clone(&rules), fixture::catalogue())
                            .unwrap();
                        assert_eq!(g.state_hash(), previous);
                    }
                    g.step_observing(|w| {
                        assert_eq!(w.tick, t);
                        for (i, h) in w.houses.iter().enumerate() {
                            count += h.pending.len();
                            trace.update(postcard::to_allocvec(&(w.tick, i, &h.pending)).unwrap());
                        }
                    });
                }
                assert!(count > 0);
                let replay = Game::run_replay(
                    g.replay(),
                    Arc::clone(&rules),
                    &map,
                    fixture::catalogue(),
                    |_| {},
                )
                .unwrap();
                assert_eq!(g.state_hash(), replay.state_hash());
                assert_eq!(
                    hex(&trace.finalize()),
                    expected[pair][level],
                    "{a} / {b} {difficulty:?}"
                );
            }
        }
    }

    // design: own AI (Deathmatch). The order for idle fighters is by
    // distance to the centre, with a separate moving-unit turn test.
    #[test]
    fn deathmatch_tactics_match_the_baseline_on_mixed_armies() {
        use crate::deathmatch::{self, Knobs, Patience, Strategy, Tactic};
        use glasnost_map::CellXY;
        use glasnost_sim::rules::{Behaviour, Kind};
        use glasnost_sim::world::Target;
        use glasnost_sim::{deathmatch as dm, testkit};
        let mut setup = fixture::setup(5);
        for h in &mut setup.houses {
            h.ai = false;
        }
        dm::configure(&mut setup);
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "league",
            fixture::catalogue(),
            setup,
        )
        .unwrap();
        let h = HouseId(0);
        let home = dm::commander(&g.world, h).unwrap().home.unwrap();
        let at = |dx, dy| CellXY::new(home.x + dx, home.y + dy);
        let mut own = Vec::new();
        for (dx, dy) in [(0, 0), (6, 0), (3, 0), (1, 0)] {
            own.push(testkit::spawn(
                &mut g.world,
                Kind::Infantry,
                "WALKER",
                0,
                at(dx, dy),
                0,
            ));
        }
        for (dx, dy) in [(4, 2), (4, -2), (7, 0), (11, 0), (10, 4)] {
            testkit::spawn(&mut g.world, Kind::Infantry, "WALKER", 1, at(dx, dy), 0);
        }
        g.world.tick = dm::BELL - 1;
        g.step();
        while !crate::scripted::thinks_at(h, g.world.tick) {
            g.step();
        }
        let w = &mut g.world;
        for (i, &id) in own.iter().enumerate() {
            let o = w.obj_mut(id).unwrap();
            o.target = None;
            if i < 2 {
                o.beh.current = Some(Behaviour::Move);
                o.dest = Some(Target::Cell(at(if i == 0 { 20 } else { 9 }, 0)));
            } else {
                o.beh.current = Some(Behaviour::Guard);
                o.dest = None;
            }
        }
        let tuned = |tactic| {
            Strategy::Tuned(Knobs {
                tactic,
                ..Knobs::DEFAULT
            })
        };
        // Frozen ordered destinations from 738bf3feb. Two equal-distance
        // targets distinguish the Hunt and Together tie breaks. Only the
        // moving fighter near the main group can turn in the held zone.
        let go = |i: usize, dx, dy| Order::Behaviour {
            actor: own[i],
            behaviour: Behaviour::Move,
            attack_move: true,
            target: None,
            dest: Some(Target::Cell(at(dx, dy))),
        };
        let hunt = vec![go(2, 4, 2), go(3, 4, 2)];
        let together = vec![go(0, 4, -2), go(1, 7, 0), go(2, 4, -2), go(3, 4, -2)];
        let held = vec![go(0, 4, -2), go(2, 4, -2), go(3, 4, -2)];
        for (strategy, expected) in [
            (Strategy::Baseline, &hunt),
            (tuned(Tactic::Hunt), &hunt),
            (tuned(Tactic::Together), &together),
            (
                tuned(Tactic::Patient(Patience {
                    ratio: 20,
                    hold: 60,
                    radius: 5,
                })),
                &held,
            ),
        ] {
            assert_eq!(
                deathmatch::think_as(w, h, 5, strategy),
                *expected,
                "{strategy:?}"
            );
        }
    }

    #[test]
    fn duplicate_saved_seat_receives_the_consumed_list() {
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .unwrap();
        g.seats.truncate(1);
        g.seats.push(g.seats[0].clone());
        let mut g = Game::load(&g.save(), fixture::rules(), fixture::catalogue()).unwrap();
        let h = g.seats[0].house();
        while !crate::scripted::thinks_at(h, g.world.tick) {
            g.step();
        }
        let mut expected = g.seats[1].clone();
        expected.think(&g.world, Some(Arc::from([])), &mut ());
        g.step();
        assert_eq!(
            postcard::to_allocvec(&g.seats[1]).unwrap(),
            postcard::to_allocvec(&expected).unwrap()
        );
    }

    /// Saves may carry house records beyond the representable owner IDs.
    #[test]
    fn extra_house_records_survive_load_and_the_first_ai_tick() {
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .unwrap();
        g.world
            .houses
            .resize(usize::from(u8::MAX) + 2, g.world.houses[0].clone());
        let mut loaded = Game::load(&g.save(), fixture::rules(), fixture::catalogue()).unwrap();
        assert_eq!(loaded.state_hash(), g.state_hash());
        loaded.step();
        assert_eq!(loaded.world.tick, 1);
    }

    #[test]
    fn a_gameplay_save_must_match_every_opponent_in_the_recorded_setup() {
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .unwrap();
        let scripts =
            [gameplay::Program::compile("memory.n = 1", &["start"], None, false).unwrap()];
        g.set_gameplay_scripts(&scripts).unwrap();
        let load = |g: &Game| {
            Game::load_with_scripts(
                &g.save(),
                fixture::rules(),
                fixture::catalogue(),
                None,
                &scripts,
            )
        };
        assert!(load(&g).is_ok());
        // Unknown strategies fall back to the default on initial setup.
        g.replay.setup.ai = vec![AiSeat {
            script: u8::MAX,
            ..AiSeat::DEFAULT
        }];
        assert!(load(&g).is_ok());
        for id in [crate::lua::ID, crate::siege::ID] {
            g.replay.setup.ai[0].script = id;
            assert!(load(&g).is_err(), "opponent {id}");
        }
        g.replay.setup.ai.clear();
        let extra = g.replay.setup.houses[0].clone();
        g.replay.setup.houses.push(extra);
        assert!(load(&g).is_err());
        g.replay.setup.houses.pop();
        assert!(load(&g).is_ok());
        g.world.houses[0].econ.setup.ai = false;
        assert!(load(&g).is_err());
        g.world.houses[0].econ.setup.ai = true;
        g.world.houses[0].role = HouseRole::Neutral;
        assert!(load(&g).is_err());
        g.world.houses[0].role = HouseRole::Player;
        g.world.houses[0].human = !g.world.houses[0].human;
        assert!(load(&g).is_err());
        g.world.houses[0].human = !g.world.houses[0].human;
        assert!(load(&g).is_ok());
        g.seats.pop();
        assert!(load(&g).is_err());
        // Even a matching omission cannot hide the loss of an opponent.
        g.world.houses[1].removed = true;
        assert!(load(&g).is_err());
    }

    #[test]
    fn saved_lua_seats_must_match_the_replay_setup() {
        use glasnost_sim::world::{AiDifficulty, AiSeat};
        let mut setup = fixture::setup(5);
        let choice = AiSeat {
            script: crate::lua::ID,
            difficulty: AiDifficulty::Hard,
        };
        setup.ai = vec![choice, choice];
        let mut g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic",
            fixture::catalogue(),
            setup,
        )
        .unwrap();
        let program = Program::compile("memory.n = (memory.n or 0) + 1").unwrap();
        g.set_lua_program(&program).unwrap();
        let load = |g: &Game| {
            Game::load_with_lua(
                &g.save(),
                fixture::rules(),
                fixture::catalogue(),
                Some(&program),
            )
        };
        assert!(load(&g).is_ok());
        g.replay.setup.ai[0].difficulty = AiDifficulty::Easy;
        assert!(load(&g).is_err());
        g.replay.setup.ai[0] = choice;
        g.seats[0] = g.seats[1].clone();
        assert!(load(&g).is_err());
        g.seats.pop();
        assert!(load(&g).is_err());
        g.seats.clear();
        assert!(load(&g).is_err());
        assert!(Game::load(&g.save(), fixture::rules(), fixture::catalogue()).is_err());
    }

    #[test]
    fn load_rejects_an_ai_choice_that_disagrees_with_its_state() {
        use glasnost_sim::world::AiSeat;
        let lua = AiSeat {
            script: crate::lua::ID,
            ..AiSeat::DEFAULT
        };
        for (actual, declared) in [(lua, AiSeat::DEFAULT), (AiSeat::DEFAULT, lua)] {
            let mut setup = fixture::setup(5);
            setup.ai = vec![actual, AiSeat::DEFAULT];
            let mut g = Game::new(
                fixture::rules(),
                &fixture::map(),
                "synthetic",
                fixture::catalogue(),
                setup,
            )
            .unwrap();
            // Same two fields as Seat, with only the declared choice changed.
            let bytes = postcard::to_allocvec(&(declared, g.seats[0].script())).unwrap();
            g.seats[0] = postcard::from_bytes(&bytes).unwrap();
            assert!(matches!(
                Game::load(&g.save(), fixture::rules(), fixture::catalogue()),
                Err(SaveError::Format(_))
            ));
        }
    }

    #[test]
    fn load_rejects_ai_seat_with_invalid_house() {
        let g = Game::new(
            fixture::rules(),
            &fixture::map(),
            "synthetic-skirmish",
            fixture::catalogue(),
            fixture::setup(5),
        )
        .expect("the synthetic skirmish loads");
        let bad_house = HouseId(g.world.houses.len() as u8);
        let bad_seat = Seat::start(
            glasnost_sim::world::AiSeat::default(),
            &g.world,
            &fixture::map(),
            bad_house,
        );
        let bad_bytes = postcard::to_allocvec(&OldRef {
            version: GAME_FORMAT_VERSION,
            world: save::save(&g.world),
            seats: &[bad_seat],
            replay: &g.replay,
        })
        .expect("the game serializes");
        assert!(matches!(
            Game::load(&bad_bytes, fixture::rules(), fixture::catalogue()),
            Err(SaveError::Format(_))
        ));
    }
}
