//! Saved games, the state hash and replays.
//!
//! A save holds the whole game state ([`World`]) in a fixed binary form
//! (postcard over serde, ordered containers only) with the
//! `sim_rules_hash` of the rules it ran under. The rules and the theater's
//! tile catalogue are given again on load; derived data (regions) is
//! rebuilt. The state hash is SHA-256 of the same bytes, so a state and its
//! save/load round trip hash alike.

use std::sync::Arc;

use glasnost_map::Map;
use glasnost_map::terrain::TileCatalogue;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::load::{self, LoadError};
use crate::mod_options::ModOptions;
use crate::orders::{self, Order};
use crate::rules::{Kind, SimRules};
use crate::world::{GameSetup, House, HouseId, World};

mod replay_codec;
pub use replay_codec::accepted_replay_version;

/// Format version of saves and replays.
// nocite: version number of our own save format
pub const FORMAT_VERSION: u32 = 228;

// nocite: design: the high bit announces a required upgrade section.
// An older reader must refuse the save, never ignore the trailing data.
const UPGRADE_BIT: u32 = 1 << 31;
// nocite: design: bit 30 announces a required gameplay extension section.
// Composes with UPGRADE_BIT while keeping ordinary worlds byte-identical.
const GAMEPLAY_EXT_BIT: u32 = 1 << 30;
// nocite: design: bit 29 requires the bounded action section before gameplay_ext.
const MOD_ACTION_BIT: u32 = 1 << 29;
// nocite: design: #634 bit 28 requires the bounded mod HUD section before gameplay_ext.
const MOD_HUD_BIT: u32 = 1 << 28;
// nocite: design: maximum encoded progress for 256 houses and 4096 actor uses.
const MAX_ACTION_BYTES: usize = 512 * 1024;
// nocite: design: #634 maximum encoded mod HUD state (208 records).
const MAX_HUD_BYTES: usize = crate::mod_hud::MAX_HUD_SAVE_BYTES;
// nocite: design: combined mask of recognized world save extension bits
const EXT_MASK: u32 = UPGRADE_BIT | GAMEPLAY_EXT_BIT | MOD_ACTION_BIT | MOD_HUD_BIT;

/// The version on a snapshot of this world.
pub fn format_version(w: &World) -> u32 {
    let mut v = FORMAT_VERSION;
    if w.upgrades.is_some() {
        v |= UPGRADE_BIT;
    }
    if w.mod_actions.is_some() {
        v |= MOD_ACTION_BIT;
    }
    if w.mod_hud.is_some() {
        v |= MOD_HUD_BIT;
    }
    if w.gameplay_ext.as_ref().is_some_and(|g| !g.is_empty()) {
        v |= GAMEPLAY_EXT_BIT;
    }
    v
}

/// Postcard state shared by normal saves, the fast network snapshot and
/// both hash writers. Ordinary worlds keep their exact byte layout.
#[derive(Serialize)]
pub struct State<'a> {
    world: &'a World,
    #[serde(skip_serializing_if = "Option::is_none")]
    upgrades: Option<&'a crate::upgrades::Progress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mod_actions: Option<&'a crate::mod_actions::Progress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    mod_hud: Option<&'a crate::mod_hud::State>,
    #[serde(skip_serializing_if = "Option::is_none")]
    gameplay_ext: Option<&'a crate::gameplay::GameplayExt>,
}

/// Borrow the entire simulation state without cloning the world.
pub fn state(w: &World) -> State<'_> {
    State {
        world: w,
        upgrades: w.upgrades.as_deref(),
        mod_actions: w.mod_actions.as_deref(),
        mod_hud: w.mod_hud.as_deref(),
        gameplay_ext: w.gameplay_ext.as_deref().filter(|g| !g.is_empty()),
    }
}

/// A saved game.
#[derive(Serialize, Deserialize)]
struct Save {
    version: u32,
    rules_hash: String,
    world: World,
}

/// Why a save or replay could not be read.
#[derive(Debug, PartialEq, Eq)]
pub enum SaveError {
    /// Not a save of this format.
    Format(String),
    /// Saved under other rules.
    RulesMismatch {
        /// The hash in the save.
        saved: String,
        /// The hash of the rules given.
        given: String,
    },
    /// The replay's game could not be set up.
    Load(LoadError),
}

impl std::fmt::Display for SaveError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SaveError::Format(e) => write!(f, "not a readable save: {e}"),
            SaveError::RulesMismatch { saved, given } => {
                write!(
                    f,
                    "saved under rules {saved}, but the rules given are {given}"
                )
            }
            SaveError::Load(e) => write!(f, "{e:?}"),
        }
    }
}

impl std::error::Error for SaveError {}

/// [`Save`] with the world borrowed: the same fields in the same order, so
/// the same bytes, written without a copy of the world (#410).
#[derive(Serialize)]
struct SaveRef<'a> {
    version: u32,
    rules_hash: &'a str,
    world: State<'a>,
}

/// A postcard output that hashes the bytes as they are written instead of
/// keeping them (#410). Postcard writes most fields a byte at a time, so the
/// bytes gather in a small buffer and reach the hash in runs (#538): the
/// same bytes in the same order, so the same digest.
struct Hashing {
    hash: Sha256,
    buf: [u8; HASH_BUFFER],
    len: usize,
}

// nocite: design: perf (#538) (bytes gathered before each hash update)
const HASH_BUFFER: usize = 4096;

impl Hashing {
    fn new() -> Self {
        Self {
            hash: Sha256::new(),
            buf: [0; HASH_BUFFER],
            len: 0,
        }
    }

    fn flush(&mut self) {
        self.hash.update(&self.buf[..self.len]);
        self.len = 0;
    }
}

impl postcard::ser_flavors::Flavor for Hashing {
    type Output = Sha256;

    fn try_push(&mut self, data: u8) -> postcard::Result<()> {
        if self.len == HASH_BUFFER {
            self.flush();
        }
        self.buf[self.len] = data;
        self.len += 1;
        Ok(())
    }

    fn try_extend(&mut self, data: &[u8]) -> postcard::Result<()> {
        if data.len() <= HASH_BUFFER - self.len {
            self.buf[self.len..self.len + data.len()].copy_from_slice(data);
            self.len += data.len();
        } else {
            self.flush();
            self.hash.update(data);
        }
        Ok(())
    }

    fn finalize(mut self) -> postcard::Result<Sha256> {
        self.flush();
        Ok(self.hash)
    }
}

/// The state hash: SHA-256 of the state's bytes, hexadecimal. The bytes
/// are hashed as they are written, never held whole (#410). Serialization
/// of plain data cannot fail; if it ever did, hashing nothing would hide
/// every difference, so it panics instead.
pub fn state_hash(w: &World) -> String {
    let h = postcard::serialize_with_flavor(&state(w), Hashing::new())
        .expect("the game state serializes");
    hex(&h.finalize())
}

// nocite: hexadecimal text encoding of a digest
fn hex(b: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(b.len() * 2);
    for &x in b {
        s.push(char::from(DIGITS[usize::from(x >> 4)]));
        s.push(char::from(DIGITS[usize::from(x & 15)]));
    }
    s
}

/// Saves a game.
pub fn save(w: &World) -> Vec<u8> {
    let s = SaveRef {
        version: format_version(w),
        rules_hash: &w.rules().hash,
        world: state(w),
    };
    postcard::to_allocvec(&s).expect("the game state serializes")
}

/// Loads a game saved by [`save`] under the same rules.
pub fn load(
    bytes: &[u8],
    rules: Arc<SimRules>,
    catalogue: Arc<TileCatalogue>,
) -> Result<World, SaveError> {
    let (s, tail): (Save, _) =
        postcard::take_from_bytes(bytes).map_err(|e| SaveError::Format(e.to_string()))?;
    if (s.version & !EXT_MASK) != FORMAT_VERSION {
        return Err(SaveError::Format(format!("format version {}", s.version)));
    }
    if s.rules_hash != rules.hash {
        return Err(SaveError::RulesMismatch {
            saved: s.rules_hash,
            given: rules.hash.clone(),
        });
    }
    let mut w = s.world;
    let tail = if s.version & UPGRADE_BIT != 0 {
        let (progress, rest) =
            postcard::take_from_bytes(tail).map_err(|e| SaveError::Format(e.to_string()))?;
        w.upgrades = progress;
        rest
    } else {
        tail
    };
    rules.validate_mod_actions().map_err(SaveError::Format)?;
    let tail = if s.version & MOD_ACTION_BIT != 0 {
        // Only expose the maximum valid prefix to the decoder. A following
        // gameplay extension has its own independent size limit.
        let prefix = &tail[..tail.len().min(MAX_ACTION_BYTES)];
        let (progress, rest) =
            postcard::take_from_bytes(prefix).map_err(|e| SaveError::Format(e.to_string()))?;
        w.mod_actions = progress;
        if w.objects.len() > crate::gameplay::MAX_WORLD_OBJECTS {
            return Err(SaveError::Format("action object limit exceeded".into()));
        }
        &tail[prefix.len() - rest.len()..]
    } else {
        tail
    };
    let tail = if s.version & MOD_HUD_BIT != 0 {
        // Only expose the maximum valid prefix to the decoder. A following
        // gameplay extension has its own independent size limit.
        let prefix = &tail[..tail.len().min(MAX_HUD_BYTES)];
        let (hud, rest): (Option<Box<crate::mod_hud::State>>, _) =
            postcard::take_from_bytes(prefix).map_err(|e| SaveError::Format(e.to_string()))?;
        let Some(hud) = hud else {
            return Err(SaveError::Format("empty mod HUD section".into()));
        };
        w.mod_hud = Some(hud);
        &tail[prefix.len() - rest.len()..]
    } else {
        tail
    };
    let tail = if s.version & GAMEPLAY_EXT_BIT != 0 {
        if tail.len() > crate::gameplay::MAX_GAMEPLAY_EXT_SAVE_BYTES {
            return Err(SaveError::Format(
                "gameplay extension exceeds size cap".into(),
            ));
        }
        let (ext, rest): (Option<Box<crate::gameplay::GameplayExt>>, _) =
            postcard::take_from_bytes(tail).map_err(|e| SaveError::Format(e.to_string()))?;
        let Some(ext) = ext.filter(|g| !g.is_empty()) else {
            return Err(SaveError::Format("empty gameplay extension".into()));
        };
        w.gameplay_ext = Some(ext);
        rest
    } else {
        tail
    };
    if !tail.is_empty() || format_version(&w) != s.version {
        return Err(SaveError::Format("invalid save extension".into()));
    }
    // nocite: our own input validation (#157): a save from another peer or a damaged file is refused, not a panic
    holds_together(&w, &rules).map_err(SaveError::Format)?;
    w.rules = Some(rules);
    w.catalogue = Some(catalogue);
    crate::mod_hud::validate(&w).map_err(SaveError::Format)?;
    crate::mod_actions::validate(&w).map_err(SaveError::Format)?;
    crate::upgrades::validate(&w).map_err(SaveError::Format)?;
    crate::gameplay::validate_ext(&w).map_err(SaveError::Format)?;
    crate::regions::rebuild(&mut w);
    Ok(w)
}

/// Whether a decoded world holds together (#157): the indices that the
/// load's region rebuild and the first ticks trust without a check. Each
/// part is decoded on its own, so bytes another peer chose may give tables
/// of other lengths. Not checked (a seam): the overlay indices of the
/// grid's cells, and the ids that objects, routes and other records hold
/// of each other.
fn holds_together(w: &World, rules: &SimRules) -> Result<(), String> {
    if !w.cells.is_consistent() {
        return Err("the cell tables do not agree with the grid".into());
    }
    if !w.rng.is_consistent() || w.map_rng.as_ref().is_some_and(|r| !r.is_consistent()) {
        return Err("a random stream is broken".into());
    }
    if !w.update.is_consistent() {
        return Err("the update order is mid-pass or broken".into());
    }
    if !w
        .econ
        .shroud
        .is_consistent(w.houses.len(), w.cells.grid.len())
    {
        return Err("the shroud tables do not agree with the grid or houses".into());
    }
    for (&id, o) in &w.objects {
        if o.id != id {
            return Err(format!("object {} is filed as {}", o.id.0, id.0));
        }
        if o.owner.is_some_and(|h| usize::from(h.0) >= w.houses.len()) {
            return Err(format!("object {} has a house the game lacks", id.0));
        }
        let types = match o.kind {
            Kind::Infantry => rules.infantry.len(),
            Kind::Vehicle => rules.vehicles.len(),
            Kind::Aircraft => rules.aircraft.len(),
            Kind::Building => rules.buildings.len(),
            Kind::Terrain => rules.terrain.len(),
        };
        if usize::try_from(o.type_index).map_or(true, |t| t >= types) {
            return Err(format!("object {} has a type the rules do not have", id.0));
        }
        if o.drive
            .as_ref()
            .and_then(|d| d.track.as_ref())
            .is_some_and(|t| !t.is_consistent())
        {
            return Err(format!("object {} has a track past its end", id.0));
        }
    }
    for r in w.routes.routes.values() {
        if !r.is_consistent() {
            return Err("a route's loop starts past its steps".into());
        }
    }
    let max_id = w
        .objects
        .keys()
        .chain(w.projectiles.keys())
        .chain(w.waves.keys())
        .chain(w.pieces.keys())
        .chain(w.walkers.keys())
        .chain(w.leftovers.keys())
        .chain(w.anims.anims.keys())
        .chain(w.anims.ended.keys())
        .chain(w.depot_anims.anims.keys())
        .chain(w.domination.anims.keys())
        .chain(w.mutation.makers.keys())
        .chain(w.mutation.refused.keys())
        .chain(w.gas.systems.keys())
        .chain(w.gas.anims.keys())
        .chain(w.update.order.iter())
        .map(|id| id.0)
        .max();
    if (w.reserves_max_id() && w.next_id == u32::MAX) || max_id.is_some_and(|m| w.next_id <= m) {
        return Err("next_id does not exceed every object id in the save".into());
    }
    for h in &w.houses {
        if !h.pending.iter().all(crate::orders::in_window) {
            return Err("a pending order carries a cell outside the window".into());
        }
    }
    Ok(())
}

/// A replay: the rules hash, the game setup and every order with the tick
/// in which it was issued. The map is named, not stored.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replay {
    /// Format version, without binary extension flags.
    pub version: u32,
    /// `sim_rules_hash`, extended by the Game driver for Lua and mod inputs.
    pub rules_hash: String,
    /// The map's name, for the reader.
    pub map: String,
    /// The setup (seed included).
    pub setup: GameSetup,
    /// Orders as (tick issued, house, order), sorted by tick and in issue
    /// order within a tick ([`Replay::record`] keeps that order).
    pub orders: Vec<(i32, HouseId, Order)>,
    /// Number of ticks the replay runs.
    pub ticks: i32,
    /// Canonical mod values fixed at match start, including declared defaults.
    pub mod_options: ModOptions,
    /// Authoritative mission identity when this replay belongs to a campaign mission (`#631`).
    pub mission: Option<crate::mission::MissionKey>,
}

// spec: S-0213 claim 16c. A route can queue a point after the order
// boundary. It is already part of the world and never a journal entry.
fn pending_inputs(house: &House) -> impl Iterator<Item = &Order> {
    house
        .pending
        .iter()
        .filter(|o| !matches!(o, Order::Routed(_)))
}

impl Replay {
    /// A new, empty replay.
    pub fn new(rules: &SimRules, map: &str, setup: GameSetup) -> Self {
        Self {
            version: FORMAT_VERSION,
            rules_hash: rules.hash.clone(),
            map: map.to_owned(),
            setup,
            orders: Vec::new(),
            ticks: 0,
            mod_options: ModOptions::default(),
            mission: None,
        }
    }

    /// The replay's bytes.
    pub fn to_bytes(&self) -> Vec<u8> {
        postcard::to_allocvec(self).expect("a replay serializes")
    }

    /// Reads a replay.
    pub fn from_bytes(b: &[u8]) -> Result<Self, SaveError> {
        let (r, tail) =
            postcard::take_from_bytes(b).map_err(|e| SaveError::Format(e.to_string()))?;
        if !tail.is_empty() {
            return Err(SaveError::Format("unexpected data after replay".into()));
        }
        Ok(r)
    }

    /// Records an order issued in tick `tick`, after every order recorded
    /// for the same or an earlier tick.
    pub fn record(&mut self, tick: i32, house: HouseId, order: Order) {
        let at = self.orders.partition_point(|o| o.0 <= tick);
        self.orders.insert(at, (tick, house, order));
    }

    fn due(&self, tick: i32) -> &[(i32, HouseId, Order)] {
        let from = self.orders.partition_point(|o| o.0 < tick);
        let orders = &self.orders[from..];
        &orders[..orders.partition_point(|o| o.0 == tick)]
    }

    /// An action game can be saved partway through the current tick's
    /// inputs. Verify the journal in each queue's order, including ordinary
    /// commands whose relative position may change the result of an ability.
    pub fn pending_matches(&self, w: &World) -> bool {
        // spec: S-0213 claims 1–3. Orders are pending until the next step.
        if self.orders.first().is_some_and(|o| o.0 < 0)
            || self.orders.last().is_some_and(|o| o.0 > self.ticks)
            || !self.orders.is_sorted_by_key(|o| o.0)
            || self.orders.iter().any(|o| matches!(o.2, Order::Routed(_)))
        {
            return false;
        }
        let mut queues: Vec<_> = w.houses.iter().map(pending_inputs).collect();
        if w.econ.end.finished {
            // nocite: design #631 R6 P2.1: finished saves carry no pending inputs
            // and no orders at or beyond the completed tick count.
            if self.orders.last().is_some_and(|o| o.0 >= self.ticks) {
                return false;
            }
            return queues.iter_mut().all(|q| q.next().is_none());
        }
        for (_, h, order) in self.due(self.ticks) {
            let i = usize::from(orders::pending_house(w, *h, order).0);
            if queues.get_mut(i).and_then(Iterator::next) != Some(order) {
                return false;
            }
        }
        queues.iter_mut().all(|q| q.next().is_none())
    }

    /// Issue the orders recorded for the world's current tick. A loaded
    /// save can already hold a prefix. See [`Replay::run_on`].
    pub fn issue_due(&self, w: &mut World) {
        self.issue_after(w, 0);
    }

    fn issue_after(&self, w: &mut World, held: usize) {
        for (_, h, o) in self.due(w.tick).iter().skip(held) {
            orders::issue(w, *h, o.clone());
        }
    }

    /// Runs a simulation-only replay, calling `each` after every tick.
    /// Replays with mod options require the Game driver to verify their
    /// identity and supply their values to any gameplay programs.
    pub fn run(
        &self,
        rules: Arc<SimRules>,
        map: &Map,
        catalogue: Arc<TileCatalogue>,
        each: impl FnMut(&World),
    ) -> Result<World, SaveError> {
        if !self.mod_options.is_empty() {
            return Err(SaveError::Format(
                "replay with mod options requires the Game driver".into(),
            ));
        }
        if self.mission.is_some() {
            return Err(SaveError::Format(
                "mission replay requires the Game driver".into(),
            ));
        }
        if self.rules_hash != rules.hash {
            return Err(SaveError::RulesMismatch {
                saved: self.rules_hash.clone(),
                given: rules.hash.clone(),
            });
        }
        let mut w = load::new_game(rules, map, catalogue, &self.setup).map_err(SaveError::Load)?;
        self.run_on(&mut w, self.ticks, each);
        Ok(w)
    }

    /// Continues the replay on a world (a new game or a loaded save) up to
    /// tick `until` (counted by [`crate::tick::ticks_run`]), calling `each`
    /// after every tick. No tick runs after the final one (S-0414 claim 8).
    /// `each` sees the effects of its tick only: the replay takes them
    /// afterwards, as a drawing driver would (they are presentation, neither
    /// saved nor hashed; #398). An action save can already hold a prefix
    /// of this tick's inputs alongside points issued by the simulation.
    pub fn run_on(&self, w: &mut World, until: i32, mut each: impl FnMut(&World)) {
        let mut held = if w.mod_actions.is_some() {
            w.houses.iter().map(|h| pending_inputs(h).count()).sum()
        } else if w.houses.iter().any(|h| !h.pending.is_empty()) {
            // design: #333. Legacy recordings assume a save holds the entire tick.
            usize::MAX
        } else {
            0
        };
        // spec: S-0201 claim 1 and S-0414 claim 8 (the final tick leaves the tick number at itself; no tick runs after it)
        while crate::tick::ticks_run(w) < until && !w.econ.end.finished {
            self.issue_after(w, std::mem::take(&mut held));
            crate::tick::step(w);
            each(w);
            w.effects.clear();
        }
        // A recording may end after input but before the corresponding
        // step. Restore that pending suffix only at the recording boundary.
        if w.mod_actions.is_some() && until == self.ticks && w.tick == until && !w.econ.end.finished
        {
            self.issue_after(w, held);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit;
    use crate::world::ObjectId;

    // nocite: design #632. The upgrade, action and gameplay sections are
    // independent and mandatory whenever their bits are present.
    #[test]
    fn mod_action_save_sections_are_framed_and_checked_together() {
        let mut r = testkit::ruleset();
        let defs = glasnost_rules::jsonc::parse(
            r#"{
            "actions":[{"id":"scan","label":"Scan","kind":"ability","target":"cell",
                        "effect":{"reveal":{"radius":1}}}]
        }"#,
        )
        .unwrap();
        r.sim.general.mod_actions = Some(glasnost_rules::de::from_node(&defs).unwrap());
        let mut w = testkit::game_with(&r, 32, 7);
        w.econ.end.active = true;
        crate::upgrades::start(&mut w);
        crate::mod_actions::start(&mut w);
        w.activate_object_cap();
        let bytes = save(&w);
        let read = |b: &[u8]| load(b, w.rules_arc(), testkit::catalogue());
        let restored = read(&bytes).unwrap();
        assert_eq!(save(&restored), bytes);
        assert_eq!(state_hash(&restored), state_hash(&w));
        let (version, tail) = postcard::take_from_bytes::<u32>(&bytes).unwrap();
        assert_eq!(
            version,
            FORMAT_VERSION | UPGRADE_BIT | MOD_ACTION_BIT | GAMEPLAY_EXT_BIT
        );
        for bit in [UPGRADE_BIT, MOD_ACTION_BIT, GAMEPLAY_EXT_BIT] {
            let mut bad = postcard::to_allocvec(&(version ^ bit)).unwrap();
            bad.extend_from_slice(tail);
            assert!(read(&bad).is_err());
        }
        assert!(read(&bytes[..bytes.len() - 1]).is_err());
        let mut bad = bytes;
        bad.push(0);
        assert!(read(&bad).is_err());
        let mut forged = restored;
        forged.next_id = u32::MAX;
        assert!(read(&save(&forged)).is_err());
    }

    /// The save and the state hash are those of the owned bytes: a save is
    /// the postcard bytes of [`Save`] holding a copy of the world, and the
    /// hash is SHA-256 of the world's postcard bytes (#410). Checked on a
    /// game mid-fight, shots in flight, and after a save/load round trip.
    #[test]
    fn save_and_hash_are_those_of_the_owned_bytes() {
        let mut w = testkit::combat_replay(17, 140)
            .run(
                testkit::combat_rules(),
                &testkit::map(),
                testkit::catalogue(),
                |_| {},
            )
            .unwrap();
        let mut extra = 0;
        while w.projectiles.is_empty() && extra < 200 {
            crate::tick::step(&mut w);
            extra += 1;
        }
        assert!(!w.projectiles.is_empty(), "no shot in flight");
        let owned = |w: &World| {
            postcard::to_allocvec(&Save {
                version: FORMAT_VERSION,
                rules_hash: w.rules().hash.clone(),
                world: w.clone(),
            })
            .unwrap()
        };
        let digest = |w: &World| hex(&Sha256::digest(postcard::to_allocvec(w).unwrap()));
        let bytes = save(&w);
        assert_eq!(bytes, owned(&w));
        assert_eq!(state_hash(&w), digest(&w));
        let l = load(&bytes, testkit::combat_rules(), testkit::catalogue()).unwrap();
        assert_eq!(save(&l), bytes);
        assert_eq!(state_hash(&l), digest(&w));
    }

    /// The buffered hash (#538) is SHA-256 of the owned bytes whichever way
    /// they arrive: single bytes, and runs (strings) shorter than, equal to
    /// and longer than the buffer, crossing its end at every offset tried.
    #[test]
    fn buffered_hash_matches_the_owned_bytes_across_the_buffer_end() {
        for lead in [0usize, 1, 7, HASH_BUFFER - 1, HASH_BUFFER, HASH_BUFFER + 3] {
            let mut items: Vec<(u8, String)> = vec![(1, String::new()); lead];
            for (i, n) in [
                0usize,
                1,
                5,
                HASH_BUFFER - 1,
                HASH_BUFFER,
                HASH_BUFFER + 1,
                9000,
            ]
            .into_iter()
            .enumerate()
            {
                let c = char::from(b'a' + i as u8);
                items.push((i as u8, std::iter::repeat_n(c, n).collect()));
            }
            let owned = Sha256::digest(postcard::to_allocvec(&items).unwrap());
            let streamed = postcard::serialize_with_flavor(&items, Hashing::new())
                .unwrap()
                .finalize();
            assert_eq!(hex(&streamed), hex(&owned), "lead {lead}");
        }
    }

    #[test]
    fn load_rejects_inconsistent_update_order_shroud_next_id_and_track() {
        let base = testkit::combat_replay(17, 40)
            .run(
                testkit::combat_rules(),
                &testkit::map(),
                testkit::catalogue(),
                |_| {},
            )
            .unwrap();
        let rules = testkit::combat_rules();
        let cat = testkit::catalogue();
        let rejected = |w: &World| {
            matches!(
                load(&save(w), rules.clone(), cat.clone()),
                Err(SaveError::Format(_))
            )
        };
        // The untouched world loads: each case below is refused for its
        // own change alone.
        assert!(load(&save(&base), rules.clone(), cat.clone()).is_ok());

        // Mid-pass UpdateOrder is rejected.
        let mut w = base.clone();
        w.update.begin_pass();
        assert!(rejected(&w), "mid-pass update order");

        // Truncated shroud table is rejected.
        let mut w = base.clone();
        let hs = w
            .econ
            .shroud
            .houses
            .iter_mut()
            .flatten()
            .next()
            .expect("a player house keeps shroud states");
        hs.marks.pop();
        assert!(rejected(&w), "truncated shroud table");

        // More shroud tables than houses is rejected.
        let mut w = base.clone();
        w.econ.shroud.houses.push(None);
        assert!(rejected(&w), "shroud tables past the houses");

        // Stale next_id that would collide with a live object is rejected.
        let mut w = base.clone();
        w.next_id = w.objects.keys().map(|id| id.0).max().expect("objects");
        assert!(rejected(&w), "next_id at a live object");

        // An id in the update order counts too, not only the objects.
        let mut w = base.clone();
        let past = ObjectId(w.next_id);
        w.update.order.push(past);
        assert!(rejected(&w), "next_id at an id in the update order");

        // A route's loop past its steps is rejected.
        let mut w = base.clone();
        let id = *w.objects.keys().next().expect("objects");
        w.routes.routes.insert(
            id,
            crate::routes::Route {
                house: HouseId(0),
                steps: Vec::new(),
                loop_from: Some(1),
                loop_len: None,
            },
        );
        assert!(rejected(&w), "route loop past its steps");

        // Out-of-range Track::next is rejected.
        let mut w = base;
        let o = w
            .objects
            .values_mut()
            .find(|o| o.drive.is_some())
            .expect("a driving vehicle");
        o.drive.as_mut().unwrap().track = Some(crate::drive::Track {
            d: 0,
            e: None,
            target: (0, 0),
            target_cell: glasnost_map::CellXY::new(0, 0),
            height: 0,
            next: 999,
            last: (0, 0),
            cells: Vec::new(),
            crush: false,
            exit: false,
            bunker: None,
        });
        assert!(rejected(&w), "track past its end");
    }
}
