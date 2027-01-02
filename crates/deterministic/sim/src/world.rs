//! The game state: houses, objects, cells and the scenario random stream.
//!
//! Everything here is plain data that serializes deterministically: ordered
//! containers only, object IDs from a counter (never from addresses). The
//! rules ([`SimRules`]) are held beside the state and are not saved.

use std::collections::BTreeMap;
use std::sync::Arc;

use glasnost_map::terrain::TileCatalogue;
use glasnost_map::{CellXY, Theater};
use glasnost_num::F64;
use glasnost_num::geom::Facing;
use serde::{Deserialize, Serialize};

use crate::behaviour::Behaviours;
use crate::cells::Cells;
use crate::drive::DriveState;
use crate::infantry::InfantryState;
use crate::object_store::ObjectStore;
use crate::orders::Order;
use crate::path::{PathState, PathfinderChoice};
use crate::regions::Regions;
use crate::rng::Rng;
use crate::rules::{Kind, SimRules};
use crate::turning::Turning;
use crate::update::UpdateOrder;
use crate::walk::WalkState;

/// An object's stable ID, assigned from a counter at creation.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct ObjectId(pub u32);

/// A house's index in house order (S-0009 claim 19).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct HouseId(pub u8);

/// A position in leptons (S-0204 claim 1).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Pos {
    /// Map x.
    pub x: i32,
    /// Map y.
    pub y: i32,
    /// World height.
    pub z: i32,
}

impl Pos {
    /// A position.
    pub fn new(x: i32, y: i32, z: i32) -> Self {
        Self { x, y, z }
    }

    /// The cell that contains the position (S-0204 claim 2: truncation
    /// toward zero).
    pub fn cell(self) -> CellXY {
        // spec: S-0204 claim 2 (cell = (trunc(x / 256), trunc(y / 256)))
        CellXY::new(self.x / 256, self.y / 256)
    }

    /// The centre of a cell at height `z` (S-0204 claim 3).
    pub fn centre(c: CellXY, z: i32) -> Self {
        // An airburst can target the cell beyond an extreme position.
        // spec: S-0204 claim 3 (centre = (256x + 128, 256y + 128)) and S-0205 claim 1
        let centre = |v: i32| v.wrapping_mul(256).wrapping_add(128);
        Self::new(centre(c.x), centre(c.y), z)
    }
}

/// What an attack-move memory holds (S-0213 claim 6): a destination, or a
/// target only. A memory that would hold neither is removed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum AttackMoveMemory {
    /// A destination (the order had one).
    Dest(Target),
    /// A target only.
    Target(Target),
}

/// What a target, destination or guard spot names (S-0215 Terms).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Target {
    /// An object.
    Object(ObjectId),
    /// A cell.
    Cell(CellXY),
}

/// Which layer of a cell an object is in (S-0209 Terms, *cell layer*).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum Layer {
    /// The ground layer.
    #[default]
    Ground,
    /// The bridge-deck layer.
    Deck,
}

/// A house.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct House {
    /// The name pre-placed objects match (S-0009 claim 27).
    pub name: String,
    /// Country registration index.
    pub country: u32,
    /// Houses this house counts as allies, itself included (S-0209 Terms).
    pub allies: Vec<HouseId>,
    /// Human-controlled (an AI house of our engine counts as one, glossary
    /// *AI house*). A player house with this clear is a test-only
    /// computer-controlled player house (glossary; S-0215 Terms): it follows
    /// the original's computer-controlled-owner rules, as the neutral and
    /// special houses do.
    pub human: bool,
    /// House skill level (S-0209 Terms; 0 for every house of our engine in
    /// a skirmish).
    pub skill: i32,
    /// Start position index, if it has one.
    pub start: Option<u32>,
    /// The house's role in the game (S-0009 claim 19).
    pub role: HouseRole,
    /// Removed from the game by the unused-house cleanup (S-0009 claim
    /// 28): it takes no position, receives no starting units and owns
    /// nothing.
    #[serde(default)]
    pub removed: bool,
    /// Credits (S-0009 claim 45: a left-over starting-unit budget).
    pub credits: i32,
    /// Orders waiting to be applied (S-0213 claim 2).
    pub pending: Vec<Order>,
    /// Combat state (M4).
    pub combat: crate::combat::state::HouseCombat,
    /// Economy state (M5a).
    pub econ: crate::econ::HouseEcon,
    /// The base records (S-0215 claim 38).
    #[serde(default)]
    pub base: crate::base::BaseRecord,
    /// The computed arrival edge (S-0522 claim 5): 0 north, 1 east,
    /// 2 south, 3 west; it starts as north.
    #[serde(default)]
    pub computed_edge: u8,
    /// The lost-to-capture mark (S-0509 claim 11): an engineer has captured
    /// one of this house's buildings. Nothing else sets it and nothing
    /// clears it.
    #[serde(default)]
    pub lost_to_capture: bool,
    /// The infiltrated-vehicle-factory flag (S-0510 claim 5): set when one
    /// of this house's spies infiltrates another house's vehicle factory
    /// (naval yards included); clear at the start of a game and never
    /// cleared.
    #[serde(default)]
    pub infiltrated_vehicle_factory: bool,
    /// The infiltrated-infantry-factory flag (S-0510 claim 5).
    #[serde(default)]
    pub infiltrated_infantry_factory: bool,
    /// An idle test house (S-0216 claim 8, *Removal before the groups*,
    /// design): no house treats it as an enemy, so no object's target
    /// search takes its objects and no hit damages them. Only our arena's
    /// human player house sets it; every house of a game the loader starts
    /// has it clear.
    #[serde(default)]
    pub idle_test_house: bool,
    /// The periodic checks' state (S-0217 claims 2 and 3): the next check's
    /// tick and the last base hit tick. Only a test-only computer-controlled
    /// player house makes checks; every house keeps the last base hit tick.
    #[serde(default)]
    pub checks: crate::computer::Checks,
}

/// A house's role (S-0009 claim 19, glossary *house*).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum HouseRole {
    /// A player: a human player's house or a computer player's (an AI house
    /// of our engine).
    #[default]
    Player,
    /// The neutral house.
    Neutral,
    /// The special house.
    Special,
}

impl House {
    /// Whether this house counts `other` as allied (this house's view).
    pub fn allied_with(&self, other: HouseId) -> bool {
        self.allies.binary_search(&other).is_ok()
    }
}

/// An object in the world.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Object {
    /// Stable ID.
    pub id: ObjectId,
    /// Kind.
    pub kind: Kind,
    /// Type registration index within its kind.
    pub type_index: u32,
    /// Owner (terrain objects have none).
    pub owner: Option<HouseId>,
    /// Position in leptons.
    pub pos: Pos,
    /// Cell layer.
    pub layer: Layer,
    /// Hit points.
    pub health: i32,
    /// On the map (S-0213 Terms).
    pub on_map: bool,
    /// Body facing.
    pub body: Turning,
    /// Turret facing.
    pub turret: Turning,
    /// Tick of the last shot (−100 for one that never fired, S-0206 claim 9).
    pub last_fired: i32,
    /// The creation-derived report value r = x mod 65536 of the creation
    /// draw (S-0202 claim 10, Q-0327); 0 for terrain objects, which take no
    /// draw. Presentation reads it; gameplay never does.
    #[serde(default)]
    pub report_value: u16,
    /// The tick number current when this object, not a building, was last
    /// placed on the map (S-0105 claim 6, *When the turn starts*): the start
    /// of the barrel-elevation turn the renderer shows. 0 for an object the
    /// map places before the first tick; saved with the game. Presentation
    /// reads it; gameplay never does.
    #[serde(default)]
    pub placed_tick: i32,
    /// A turreted vehicle's latest turret rotation sample (S-0206 claim
    /// 17): whether its turret was turning, recorded after all the turret
    /// rows of the last tick that processed them.
    #[serde(default)]
    pub rotation_sample: bool,
    /// Behaviour slots and processing (S-0215).
    pub beh: Behaviours,
    /// Current target.
    pub target: Option<Target>,
    /// Current destination.
    pub dest: Option<Target>,
    /// Guard spot.
    pub guard_spot: Option<Target>,
    /// Queued destinations.
    pub queued_dests: Vec<Target>,
    /// Attack-move memory (S-0213 claim 6).
    pub attack_move: Option<AttackMoveMemory>,
    /// The object it is in contact with (S-0215 Terms).
    pub contact: Option<ObjectId>,
    /// Path state (S-0212).
    pub path: PathState,
    /// Drive locomotor state (S-0207).
    pub drive: Option<DriveState>,
    /// Walk locomotor state (S-0208).
    pub walk: Option<WalkState>,
    /// Infantry state (S-0107).
    pub infantry: Option<InfantryState>,
    /// Depot-cycle state (S-0314 claims 6 and 16 to 24).
    #[serde(default)]
    pub depot: crate::depot::DepotState,
    /// Teleporting locomotor state (S-0207 claim 20).
    #[serde(default)]
    pub teleport: Option<crate::teleport::TeleportState>,
    /// The spawn controller of a spawner (S-0506 claim 1).
    #[serde(default)]
    pub spawn: Option<crate::spawn::SpawnController>,
    /// Rocket flight state of a rocket missile (S-0506 claims 14 to 21).
    #[serde(default)]
    pub rocket: Option<crate::rocket::RocketState>,
    /// Parasite links (S-0614).
    #[serde(default)]
    pub parasite: Option<crate::parasite::ParasiteState>,
    /// Flight state of an aircraft with the flying locomotor (S-0501).
    #[serde(default)]
    pub air: Option<crate::air::AirState>,
    /// Naval state of a vessel (S-0504).
    #[serde(default)]
    pub naval: Option<crate::naval::NavalState>,
    /// Hover state of a vehicle with the hovering locomotor (S-0503).
    #[serde(default)]
    pub hover: Option<crate::hover::HoverState>,
    /// Flight state of a unit with the jumpjet locomotor (S-0502).
    #[serde(default)]
    pub jump: Option<crate::jump::JumpState>,
    /// Transport state: a transport's passengers, a passenger's transport
    /// (S-0507).
    #[serde(default)]
    pub transport: crate::transport::TransportState,
    /// Falling: the fall rate, whether the object is falling and the bomb
    /// mark (S-0511 claim 10, S-0312 Terms).
    #[serde(default)]
    pub fall: crate::fall::FallState,
    /// The crush-slowdown state (S-0210 claim 9).
    pub crush_slowdown: bool,
    /// Tick at which the targeting timer has run out (S-0215 claim 33).
    pub targeting_timer: i32,
    /// Tick of the object's last turn (S-0203 claim 11).
    pub last_turn: i32,
    /// For a building: its foundation size.
    pub foundation: (i32, i32),
    /// A follower car's leader (S-0009 claim 41, glossary *follower car*).
    pub leader: Option<ObjectId>,
    /// Speed multiplier (S-0208 Terms) or speed bonus factor (S-0207
    /// claim 13), a double; 1.0 at creation.
    pub speed_bonus: F64,
    /// Combat state (M4).
    pub combat: crate::combat::state::CombatState,
    /// Economy state (M5a).
    pub econ: crate::econ::ObjectEcon,
    /// Cloak and disguise state (S-0516).
    #[serde(default)]
    pub cloak: crate::cloak::ObjCloak,
    /// Superweapon state: protection, warp, silo launch (S-0513).
    #[serde(default)]
    pub sw: crate::superweapons::ObjSw,
    /// Garrison state: a building's occupants and shared firing index, an
    /// occupant's building (S-0508).
    #[serde(default)]
    pub structure: crate::structures::StructState,
    /// Magnetic-lift state: seized, grip, drop, wave (S-0607).
    #[serde(default)]
    pub lift: crate::lift::LiftState,
}

/// One house in the game setup.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct HouseSetup {
    /// Name pre-placed objects match.
    pub name: String,
    /// Country type name.
    pub country: String,
    /// Human-controlled (AI houses count as human, glossary *AI house*).
    pub human: bool,
    /// Chosen start position, or `None` for random.
    pub start: Option<u32>,
    /// The house's role (S-0009 claim 19).
    pub role: HouseRole,
    /// An AI house of our engine filling a lobby computer slot (glossary
    /// *AI house*; S-0412 claim 12): it counts as human-controlled for the
    /// unit rules, and as a computer player for the unused-house cleanup
    /// (S-0009 claim 28).
    #[serde(default)]
    pub ai: bool,
}

/// How a game is set up: everything the simulation needs besides rules and
/// map. Our engine takes the seed from the setup (S-0202 claim 8,
/// departure).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameSetup {
    /// The game seed (S-0202 claim 8).
    pub seed: u32,
    /// Game-speed index 0 … 6 (S-0201).
    pub game_speed: u8,
    /// Houses in house order (S-0009 claim 19).
    pub houses: Vec<HouseSetup>,
    /// Alliances: pairs of house indices allied both ways.
    pub alliances: Vec<(u8, u8)>,
    /// Our viewer's sandbox: skip the start positions of S-0009 claims 17 to
    /// 20 and starting units, so that a map can be watched without players.
    pub sandbox: bool,
    /// Our skirmish dummy mode, a testing tool that is not the original's
    /// (#439): no house but a person's targets a person's objects, and a
    /// person's house has no shroud. The loader marks each person-played
    /// house ([`crate::econ::setup::HouseSetupState::dummy`]); off, nothing
    /// changes.
    #[serde(default)]
    pub dummy: bool,
    /// The unit-count setting U (S-0009 claim 45).
    pub unit_count: i32,
    /// The bases setting (S-0009 claim 45).
    pub bases: bool,
    /// The other setup values of a skirmish (S-0412 claim 1).
    #[serde(default)]
    pub skirmish: crate::econ::setup::Settings,
    /// Our own AI's choice for each house, by house index (#449): which
    /// script plays an AI house and at what difficulty. A missing entry is
    /// the default script at normal ([`AiSeat::default`]). The simulation
    /// carries it for the AI and never reads it; it is not a value of the
    /// original's lobby, and it never sets a house's difficulty row (S-0412
    /// claim 5).
    #[serde(default)]
    pub ai: Vec<AiSeat>,
}

impl GameSetup {
    /// House `i`'s AI choice: its entry of [`GameSetup::ai`], else the
    /// default script at normal.
    pub fn ai_seat(&self, i: usize) -> AiSeat {
        self.ai.get(i).copied().unwrap_or_default()
    }
}

/// Our own AI's choice for one house (#449): the script, by its stable id
/// in the AI's registry, and the difficulty it plays at.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct AiSeat {
    /// The script's stable id ([`AiSeat::DEFAULT_SCRIPT`] for the default).
    pub script: u8,
    /// How well the script plays.
    pub difficulty: AiDifficulty,
}

impl AiSeat {
    /// The stable id of the default script, script 1 of the AI's registry.
    // nocite: design: own AI (#449): the registry's ids start at 1, the default script's
    pub const DEFAULT_SCRIPT: u8 = 1;

    /// The default script at normal: today's AI.
    // nocite: design: own AI (#449): the choice of a setup that names none
    pub const DEFAULT: Self = Self {
        script: Self::DEFAULT_SCRIPT,
        difficulty: AiDifficulty::Normal,
    };

    /// Whether this is the default script at normal.
    pub fn is_default(self) -> bool {
        self == Self::DEFAULT
    }
}

impl Default for AiSeat {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// How well our own AI plays (#449). It changes only the script's play,
/// never a house's rules or difficulty row (glossary *difficulty skill
/// block*; S-0412 claim 5).
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum AiDifficulty {
    /// Plays worse than normal.
    Easy,
    /// Today's play.
    #[default]
    Normal,
    /// Plays better than normal.
    Hard,
}

impl AiDifficulty {
    /// Every difficulty, easiest first.
    // nocite: design: own AI (#449): the list of our own AI's levels
    pub const ALL: [Self; 3] = [Self::Easy, Self::Normal, Self::Hard];

    /// The name the setup screen and the tools show.
    pub fn name(self) -> &'static str {
        match self {
            Self::Easy => "Easy",
            Self::Normal => "Normal",
            Self::Hard => "Hard",
        }
    }

    /// The difficulty a lower-case name (`easy`, `normal`, `hard`) names.
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|d| d.name().eq_ignore_ascii_case(s))
    }
}

/// The map's special flags that the simulation consults (S-0303 Import
/// mapping). `DestroyableBridges` is not here: a skirmish ignores it
/// (S-0511 claim 1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct MapFlags {
    /// The inert flag (S-0303 claim 2; S-0302 claim 6).
    pub inert: bool,
    /// Harvester immunity (S-0303 claim 9; S-0309 table C).
    pub harvester_immune: bool,
}

/// The game state.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct World {
    /// Tick number (S-0201 claim 1).
    pub tick: i32,
    /// The scenario random stream (S-0202).
    pub rng: Rng,
    /// The map-generator stream (S-0202 claim 13), drawn by low-bridge
    /// repair (S-0511 claim 20, F4). Seeded with 0 at session start, which is game start in our engine (S-0202 claim 13).
    #[serde(default)]
    pub map_rng: Option<Rng>,
    /// Game-speed index.
    pub game_speed: u8,
    /// Houses in house order.
    pub houses: Vec<House>,
    /// Objects by ID.
    pub objects: ObjectStore,
    /// Next object ID.
    pub next_id: u32,
    /// The update order (S-0203 claim 3).
    pub update: UpdateOrder,
    /// Cells.
    pub cells: Cells,
    /// Orders are blocked up to and including this tick (S-0201 claim 14).
    pub orders_blocked_through: i32,
    /// Projectiles in flight by object number (S-0306; in the update order).
    pub projectiles: BTreeMap<ObjectId, crate::combat::state::Projectile>,
    /// The raised effective spawn delay of each scalable projectile type
    /// a vehicle has fired (S-0306 claim 16), by projectile type.
    pub scaled_spawn_delay: BTreeMap<crate::combat::data::ProjectileId, i32>,
    /// The tracked flying objects (S-0303 Terms, F7).
    #[serde(default)]
    pub flying: crate::combat::flying::Flying,
    /// Spawned objects' launchers and released missiles (S-0506).
    #[serde(default)]
    pub spawned: crate::spawn::SpawnedObjects,
    /// Effects created since the drawing last took them (explosions,
    /// launches, deaths): presentation only, neither saved nor hashed.
    #[serde(skip)]
    pub effects: Vec<crate::combat::effects::Effect>,
    /// Provisional rules and requests met so far (diagnostics, not game
    /// state: neither saved nor hashed).
    #[serde(skip)]
    pub notes: Vec<String>,
    /// Economy, production, structures and visibility (M5a).
    pub econ: crate::econ::WorldEcon,
    /// Cloak fields, sensor and disguise-detector coverage (S-0516).
    #[serde(default)]
    pub cloak: crate::cloak::CloakWorld,
    /// Superweapon records, the storm and its clouds (S-0512, S-0513).
    #[serde(default)]
    pub sw: crate::superweapons::SwWorld,
    /// Temporal beams and erasures (S-0514).
    #[serde(default)]
    pub temporal: crate::temporal::TemporalWorld,
    /// Mind control: controllers, victims and permanent control (S-0601).
    #[serde(default)]
    pub mind: crate::mind::MindWorld,
    /// The number of building acquisitions so far (S-0518 claim 3): each
    /// placement of a building into play and each ownership change of one
    /// takes the next number as that building's acquisition rank.
    #[serde(default)]
    pub acquisitions: u64,
    /// Crate places and the any-crate mark (S-0520).
    #[serde(default)]
    pub crates: crate::crates::CrateWorld,
    /// Air-strike designators' strikes (S-0519 claims 16 to 21).
    #[serde(default)]
    pub strike: crate::strike::StrikeWorld,
    /// Radiation fields and cell radiation (S-0525).
    #[serde(default)]
    pub radiation: crate::radiation::RadWorld,
    /// Particle systems and virus-death animations (S-0613).
    #[serde(default)]
    pub gas: crate::gas::GasWorld,
    /// The magnetic waves by their number in the update order (S-0607
    /// claim 21).
    #[serde(default)]
    pub waves: BTreeMap<ObjectId, crate::lift::Wave>,
    /// The debris pieces in play by their number in the update order
    /// (S-0317 claims 1 and 6).
    #[serde(default)]
    pub pieces: BTreeMap<ObjectId, crate::pieces::Piece>,
    /// Disc lasers in play, the most recently fired first (S-0615 claim 12,
    /// S-0203 row 12).
    #[serde(default)]
    pub discs: Vec<crate::disc::Disc>,
    /// Burning walkers in play, by object number (S-0615 claims 4 to 11).
    #[serde(default)]
    pub walkers: BTreeMap<ObjectId, crate::walker::Walker>,
    /// Infantry-making animations and refused mutation victims (S-0611).
    #[serde(default)]
    pub mutation: crate::mutation::MutationWorld,
    /// Drain links (S-0608): the drained buildings and each drainer's
    /// partner.
    #[serde(default)]
    pub drain: crate::drain::DrainWorld,
    /// Route mode's points and routes (S-0213 claims 16 to 17).
    pub routes: crate::routes::RouteWorld,
    /// The psychic domination (S-0612).
    #[serde(default)]
    pub domination: crate::domination::DominationWorld,
    /// The repair depots' modelled slot animations (S-0108 claim 20).
    #[serde(default)]
    pub depot_anims: crate::depot_anim::DepotAnimWorld,
    /// The ordinary animations in play (S-0109, S-0203 claim 2).
    #[serde(default)]
    pub anims: crate::anims::AnimWorld,
    /// The game-wide lighting state (S-0104).
    #[serde(default)]
    pub lighting: crate::lighting::LightWorld,
    /// Map triggers (S-0011).
    pub triggers: crate::triggers::TriggerState,
    /// The map's theater.
    pub theater: Theater,
    /// The map's special flags that the simulation consults (S-0303
    /// Import mapping).
    #[serde(default)]
    pub map_flags: MapFlags,
    /// The start position marks of positions 0 … 15 (S-0009 claim 29):
    /// present when the map's header count is 9 or more, and from the late
    /// phase on when the unused-house cleanup has removed a house (claim
    /// 21). They hold the early-phase marks between the two phases (for the
    /// map objects' "player at position X") and the late-phase marks from
    /// the late phase on (for References, read by current places). Never
    /// consulted when absent.
    #[serde(default)]
    pub start_marks: Option<Vec<i32>>,
    /// The hover slots (S-0502 Terms): the jumpjet that holds the slot of a
    /// cell, at most one per cell.
    #[serde(default)]
    pub jump_slots: BTreeMap<CellXY, ObjectId>,
    /// The corridor exemption of buildings and aircraft (S-0212 claim 13).
    #[serde(default)]
    pub threat: crate::threat::ThreatWorld,
    /// The leftovers of the tick that has run last (S-0203 claim 13): the
    /// objects of the four kinds removed in it, kept to its end and gone
    /// at the start of the next tick. Only the defeat sweep reads them
    /// (`crate::leftover`).
    #[serde(default)]
    pub leftovers: BTreeMap<ObjectId, crate::leftover::Leftover>,
    /// The pathfinder in use (S-0212, behind a swappable interface).
    pub pathfinder: PathfinderChoice,
    /// The rules (not saved).
    #[serde(skip)]
    pub rules: Option<Arc<SimRules>>,
    /// The theater's tile catalogue (not saved; given again on load).
    #[serde(skip)]
    pub catalogue: Option<Arc<TileCatalogue>>,
    /// Regions and reach regions (derived; rebuilt on load).
    #[serde(skip)]
    pub regions: Regions,
    /// Working memory of the path search (not state).
    #[serde(skip)]
    pub scratch: std::cell::RefCell<crate::path::SearchScratch>,
    /// The walkers with a locomotion of their own under way, that of their
    /// update (`walk::tick`) or an extra one at a scatter
    /// (`walk::extra_locomotion`), innermost last (S-0208 claim 6, *Requests
    /// sent from an extra locomotion*, our engine's bound). Empty between
    /// calls, so neither saved nor hashed.
    #[serde(skip)]
    pub locomotion_under_way: Vec<ObjectId>,
    /// The death-weapon chain under way inside one killing hit (S-0312
    /// claim 33): the kept rests of the steps stopped at a death weapon and
    /// the death weapon to set off next. Empty between calls, so neither
    /// saved nor hashed.
    #[serde(skip)]
    pub death_chain: crate::combat::death::DeathChain,
    /// Which rarer back-references exist, noted inside one removal so that
    /// its walks that would find nothing are skipped (`crate::census`,
    /// #402). Empty between actions, so neither saved nor hashed.
    #[serde(skip)]
    pub census: Option<crate::census::Census>,
    /// The turn pass of the tick under way has run (S-0203 claim 1): what
    /// is made from here to the end of the tick has its first turn in the
    /// next tick (S-0513 claim 46, #352). False between ticks, so neither
    /// saved nor hashed.
    #[serde(skip)]
    pub after_turn_pass: bool,
    /// The movement trace of the pathing-report tool (M8 A4): off unless
    /// switched on, never saved, hashed, cloned or read by the simulation.
    #[serde(skip)]
    pub trace: crate::trace::Slot,
    /// Gameplay mod subscriptions and events during a single tick. The game
    /// drains these before any checkpoint. Absent outside a subscribed tick.
    #[serde(skip)]
    pub gameplay_events: Option<Box<crate::gameplay::Events>>,
    /// Optional skirmish progress. Saved and hashed by the versioned
    /// extension in `save` so standard matches keep their exact bytes.
    #[serde(skip)]
    pub upgrades: Option<Box<crate::upgrades::Progress>>,
    /// Doctrine ownership and ability usage. Stored in the optional save extension.
    #[serde(skip)]
    pub mod_actions: Option<Box<crate::mod_actions::Progress>>,
    /// Declarative mod HUD widgets and world-space indicators (#634). Saved
    /// and hashed via the `MOD_HUD_BIT` extension so ordinary worlds keep
    /// their exact bytes.
    #[serde(skip)]
    pub mod_hud: Option<Box<crate::mod_hud::State>>,
    /// Presentation only. Houses whose admitted action failed at the last
    /// order boundary, in house order. At most one action per house (#632).
    #[serde(skip)]
    pub failed_mod_actions: Vec<HouseId>,
    /// Optional gameplay-mod simulation state (power offsets, victory override,
    /// per-entity lifetime tags). Saved and hashed via the versioned extension
    /// in `save` so standard matches keep their exact bytes.
    #[serde(skip)]
    pub gameplay_ext: Option<Box<crate::gameplay::GameplayExt>>,
    /// Derived from the installed programs, including before the first v2
    /// mutation. Reserve the last ID without enabling other gameplay limits.
    #[serde(skip)]
    pub v2_id_reserve: bool,
    /// Transient object-cap reservation active while applying gameplay actions
    /// so synchronous secondary object creation (e.g. building survivors, crew,
    /// mutation, free units, production restarts) obeys `gameplay::MAX_WORLD_OBJECTS`.
    /// `Some(reserve)` reserves `reserve` extra slots (e.g. for a transform's replacement).
    #[serde(skip)]
    pub gameplay_object_cap: Option<usize>,
    /// Transient per-tick cumulative counter of secondary operations (cluster
    /// detonations, fragments, airburst children, debris animations/pieces,
    /// missile-maker replacements and search work) in capped gameplay-scripted
    /// matches. Reset once per game step across all gameplay dispatches.
    #[serde(skip)]
    pub scripted_secondary_ops: u32,
    /// Creation work in this complete capped game step, including deferred
    /// attempts, discarded placements and objects already removed from play.
    #[serde(skip)]
    pub scripted_creations: usize,
}

impl World {
    /// The rules.
    pub fn rules(&self) -> &SimRules {
        self.rules.as_deref().expect("world has rules")
    }

    /// A shared handle on the rules.
    pub fn rules_arc(&self) -> Arc<SimRules> {
        self.rules.clone().expect("world has rules")
    }

    /// An object.
    #[inline]
    pub fn obj(&self, id: ObjectId) -> Option<&Object> {
        self.objects.get(&id)
    }

    /// An object, for writing.
    #[inline]
    pub fn obj_mut(&mut self, id: ObjectId) -> Option<&mut Object> {
        self.objects.get_mut(&id)
    }

    /// Whether house `a` counts house `b` as allied (`a`'s view; S-0209
    /// Terms). An object without an owner is allied with no house.
    pub fn allied(&self, a: Option<HouseId>, b: Option<HouseId>) -> bool {
        match (a, b) {
            (Some(a), Some(b)) => self
                .houses
                .get(usize::from(a.0))
                .is_some_and(|h| h.allied_with(b)),
            _ => false,
        }
    }

    /// Whether object `id` belongs to an idle test house
    /// ([`House::idle_test_house`]; S-0216 claim 8, *Removal before the
    /// groups*).
    pub fn of_idle_house(&self, id: ObjectId) -> bool {
        self.obj(id)
            .and_then(|o| o.owner)
            .and_then(|h| self.houses.get(usize::from(h.0)))
            .is_some_and(|h| h.idle_test_house)
    }

    /// Whether house `h` is a house of a dummy-mode game's person
    /// ([`crate::econ::setup::HouseSetupState::dummy`], #439).
    pub fn dummy_house(&self, h: Option<HouseId>) -> bool {
        // design: #439 (dummy mode marks the person-played houses at game start)
        h.and_then(|h| self.houses.get(usize::from(h.0)))
            .is_some_and(|x| x.econ.setup.dummy)
    }

    /// Whether dummy mode spares the objects of house `target` from those
    /// of house `actor` (#439): `target` is a dummy-mode house and `actor`
    /// is not, so `actor`'s objects never take `target`'s as a target and
    /// its AI never aims at them. The dummy house's own objects are spared
    /// nothing. During the Deathmatch truce everyone is protected.
    pub fn dummy_spares(&self, actor: Option<HouseId>, target: Option<HouseId>) -> bool {
        // design: #439 (the flag first: no house is marked with dummy mode off)
        crate::deathmatch::preparing(self) || (self.dummy_house(target) && !self.dummy_house(actor))
    }

    /// The facing an object's body has now.
    pub fn body_facing(&self, id: ObjectId) -> Facing {
        self.obj(id).map_or(0, |o| o.body.value(self.tick))
    }

    /// A new object ID.
    pub fn new_id(&mut self) -> ObjectId {
        let id = ObjectId(self.next_id);
        self.next_id += 1;
        id
    }

    /// A v2 save requires a spare ID even before a script mutates the world.
    pub(crate) fn reserves_max_id(&self) -> bool {
        self.v2_id_reserve || self.object_cap_active()
    }

    /// Allocate without overflowing or invalidating the match's next save.
    /// Legacy matches can advance all the way to `u32::MAX`.
    pub(crate) fn try_new_id(&mut self) -> Option<ObjectId> {
        // A transform can release aircraft and trigger explosions while
        // removing its source. Leave room for the entire replacement set.
        if !self.has_id_headroom(1, self.gameplay_object_cap.unwrap_or(0)) {
            return None;
        }
        Some(self.new_id())
    }

    /// Whether a gameplay script overrides default elimination checks.
    pub fn override_victory(&self) -> bool {
        self.gameplay_ext
            .as_ref()
            .is_some_and(|g| g.override_victory)
    }

    /// Mutable access to the optional gameplay extension, allocating it if absent.
    pub fn gameplay_ext_mut(&mut self) -> &mut crate::gameplay::GameplayExt {
        self.gameplay_ext.get_or_insert_with(Default::default)
    }

    /// Drop `gameplay_ext` when all of its fields are back to default/empty.
    pub fn prune_gameplay_ext(&mut self) {
        if self.gameplay_ext.as_ref().is_some_and(|g| g.is_empty()) {
            self.gameplay_ext = None;
        }
    }

    /// Whether allocating `count` IDs (while reserving `reserve` additional IDs)
    /// fits within the remaining non-overflowing ID space (`< u32::MAX` in
    /// v2 or capped worlds, `<= u32::MAX` in legacy worlds).
    pub(crate) fn has_id_headroom(&self, count: usize, reserve: usize) -> bool {
        count.saturating_add(reserve) <= self.id_headroom()
    }

    fn id_headroom(&self) -> usize {
        let limit = if self.reserves_max_id() {
            u32::MAX - 1
        } else {
            u32::MAX
        };
        usize::try_from(limit.saturating_sub(self.next_id)).unwrap_or(usize::MAX)
    }

    /// Whether house `h` was defeated via gameplay script `defeat_house` and
    /// therefore locked from issuing external unit/building control orders.
    pub(crate) fn is_defeated_locked(&self, h: HouseId) -> bool {
        self.gameplay_ext
            .as_ref()
            .is_some_and(|g| g.defeated_locked.contains(&h))
    }

    /// Object limits apply during gameplay action application, throughout
    /// a match with mod actions, and after the first v2 script mutation.
    pub fn object_cap_active(&self) -> bool {
        self.mod_actions.is_some()
            || self.gameplay_object_cap.is_some()
            || self.gameplay_ext.as_ref().is_some_and(|g| g.object_cap)
    }

    /// Commit the first v2 mutation. Apply the persistent field budgets
    /// to effects created before this action, in their original order.
    pub fn activate_object_cap(&mut self) {
        if !self.gameplay_ext.as_ref().is_some_and(|g| g.object_cap) {
            self.gameplay_ext_mut().object_cap = true;
            crate::econ::shroud::limit_running_gaps(self);
            crate::radiation::limit_running_fields(self);
        }
    }

    /// Reset both independent gameplay allowances once per complete step.
    pub fn reset_scripted_secondary(&mut self) {
        self.scripted_secondary_ops = 0;
        self.scripted_creations = 0;
    }

    // nocite: design: bound cumulative creation independently of live capacity
    const MAX_SCRIPTED_CREATIONS_PER_STEP: usize = 4_096;

    /// Flight preflight can stop counting as soon as any of these limits
    /// is exceeded. Pending creations reserve IDs and live slots only.
    pub(crate) fn flight_capacity(&self) -> usize {
        let ids = self.id_headroom();
        if !self.object_cap_active() {
            return ids;
        }
        let live = crate::gameplay::MAX_WORLD_OBJECTS.saturating_sub(self.objects.len());
        ids.min(live)
            .saturating_sub(self.gameplay_object_cap.unwrap_or(0))
            .min(Self::MAX_SCRIPTED_CREATIONS_PER_STEP.saturating_sub(self.scripted_creations))
    }

    pub(crate) fn creation_budget_fits(&self, count: usize) -> bool {
        self.scripted_creations.saturating_add(count) <= Self::MAX_SCRIPTED_CREATIONS_PER_STEP
    }

    /// Charge an entire creation set before allocating its first member or
    /// removing a transform source. Removal never refunds creation work.
    pub(crate) fn reserve_scripted_creation(&mut self, count: usize) -> bool {
        if !self.creation_budget_fits(count) {
            return false;
        }
        self.scripted_creations += count;
        true
    }

    /// Consumes one unit of the per-tick cumulative secondary-effect budget
    /// (cluster detonations, fragments, airburst children, debris animations,
    /// voxel pieces, missile-maker replacements, firing and approach searches)
    /// when `object_cap_active()` is enabled. Always returns `true` for
    /// unscripted and legacy v1 matches.
    pub(crate) fn consume_scripted_secondary(&mut self) -> bool {
        // nocite: design: cumulative per-tick cap on secondary detonations, projectiles, debris and animations in gameplay-scripted matches
        const MAX_SCRIPTED_SECONDARY_PER_TICK: u32 = 2_048;
        if !self.object_cap_active() {
            return true;
        }
        if self.scripted_secondary_ops >= MAX_SCRIPTED_SECONDARY_PER_TICK {
            return false;
        }
        self.scripted_secondary_ops += 1;
        true
    }

    /// Check ID and live capacity, including a deferred FreeUnit in capped
    /// matches. Charge the immediate set once, even outside a script action:
    /// deferred effects such as infantry makers can discard it on every retry.
    pub(crate) fn gameplay_can_create(&mut self, kind: Kind, type_index: u32) -> bool {
        let capped = self.object_cap_active();
        // Every set has a root. Skip the lookups once no root can fit.
        if capped && !self.creation_budget_fits(1) {
            return false;
        }
        let immediate = crate::objects::creation_set_size(self, kind, type_index);
        if !capped {
            return self.has_id_headroom(immediate, 0);
        }
        let reserve = self.gameplay_object_cap.unwrap_or(0);
        let mut cost = immediate;
        // spec: S-0402 claim 18 (grand opening checks the vehicle's own set again)
        if kind == Kind::Building
            && let Some(free) = crate::econ::production::free_unit(self, type_index)
        {
            cost = cost.saturating_add(crate::objects::creation_set_size(
                self, free.kind, free.index,
            ));
        }
        if !self.has_id_headroom(cost, reserve) {
            return false;
        }
        self.objects
            .len()
            .saturating_add(cost)
            .saturating_add(reserve)
            <= crate::gameplay::MAX_WORLD_OBJECTS
            && self.reserve_scripted_creation(immediate)
    }

    /// Remove any gameplay tags attached to `id` and drop empty extension state.
    pub fn prune_gameplay_tags(&mut self, id: ObjectId) {
        if let Some(ext) = self.gameplay_ext.as_deref_mut()
            && ext.tags.remove(&id).is_some()
        {
            self.prune_gameplay_ext();
        }
    }

    /// Remove per-object gameplay metadata (tags) when `id` leaves the world
    /// and drop empty extension state.
    pub fn prune_gameplay_object(&mut self, id: ObjectId) {
        self.prune_gameplay_tags(id);
    }

    /// Maximum retained diagnostic messages in a capped gameplay match.
    pub const MAX_SCRIPTED_NOTES: usize = 256; // nocite: design: bound storage and duplicate scans

    /// Records a note (a provisional rule met or a request that applies).
    pub fn note(&mut self, text: impl Into<String>) {
        if self.notes.len() >= Self::MAX_SCRIPTED_NOTES && self.object_cap_active() {
            return;
        }
        let t = text.into();
        if !self.notes.contains(&t) {
            self.notes.push(t);
        }
    }
}

impl World {
    /// An object's reference point (S-0204 claim 4).
    pub fn reference_point(&self, id: ObjectId) -> Pos {
        let Some(o) = self.obj(id) else {
            return Pos::default();
        };
        if o.kind == Kind::Building {
            let (fw, fh) = o.foundation;
            // spec: S-0204 claim 4 (a building: its position plus (128 × (W − 1), 128 × (H − 1), 0))
            Pos::new(o.pos.x + 128 * (fw - 1), o.pos.y + 128 * (fh - 1), o.pos.z)
        } else {
            o.pos
        }
    }
}
