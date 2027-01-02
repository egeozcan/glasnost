//! The session start (handshake): the values every peer must share before
//! the first tick, and which of them differs when they do not.
//!
//! Every peer builds its own [`StartInfo`] from its own install and the
//! lobby's setup, sends it, and compares each other peer's with its own.
//! There is no host: a peer refuses a start whose values differ from its own
//! and names the first differing [`Field`], and since the other peer
//! compares the same two values it refuses too.

use glasnost_ai::lua;
use glasnost_sim::mission::MissionKey;
use glasnost_sim::mod_options::ModOptions;
use glasnost_sim::save::Replay;
use glasnost_sim::world::{GameSetup, HouseRole};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Who plays a slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum SlotKind {
    /// A person, on the peer of the same slot number. Its orders cross the
    /// network in that peer's frames.
    Human,
    /// Our own AI (`glasnost_ai`), run by every peer inside the tick. Its
    /// orders never cross the network and it has no frames.
    Computer,
    /// A saved human army explicitly left idle. It stays human in the
    /// simulation but has no peer, input frames or drop timer.
    Idle,
}

/// One player slot of the session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Slot {
    /// The house the slot plays, by house index.
    pub house: u8,
    /// Who plays it.
    pub kind: SlotKind,
}

/// The lockstep parameters every peer must share.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Params {
    /// The delay of the first ticks: frames 0 to `initial_delay - 1` are
    /// sent empty at the start.
    pub initial_delay: u8,
    /// The smallest delay (at least 1).
    pub min_delay: u8,
    /// The largest delay.
    pub max_delay: u8,
    /// A state-hash checkpoint every this many ticks (at least 1).
    pub hash_every: u32,
    /// The drop grace period, in ticks: a person's slot that drops with
    /// its frames from `kept` on empty surrenders on tick `kept +
    /// grace_ticks` unless it rejoins before (N5). The relay sets it from
    /// its grace period in milliseconds and the room's game speed.
    pub grace_ticks: u32,
}

impl Default for Params {
    fn default() -> Self {
        Self {
            initial_delay: 3,   // nocite: our own netcode
            min_delay: 1,       // nocite: our own netcode
            max_delay: 30,      // nocite: our own netcode
            hash_every: 30,     // nocite: our own netcode
            grace_ticks: 1_800, // nocite: our own netcode (a minute at 30 ticks a second)
        }
    }
}

impl Params {
    /// The parameters made usable: delays of at least 1, the initial one
    /// between the smallest and the largest, checkpoints at least every
    /// tick.
    pub fn sane(self) -> Self {
        let min_delay = self.min_delay.max(1);
        let max_delay = self.max_delay.max(min_delay);
        Self {
            initial_delay: self.initial_delay.clamp(min_delay, max_delay),
            min_delay,
            max_delay,
            hash_every: self.hash_every.max(1),
            grace_ticks: self.grace_ticks,
        }
    }
}

/// The values a session starts from.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct StartInfo {
    /// The engine build, as the client names it (N3 decides the form).
    pub build: String,
    /// `sim_rules_hash` of the ruleset.
    pub rules_hash: String,
    /// The map's content hash (`game::session::content_hash` in the
    /// client).
    pub map_hash: String,
    /// SHA-256 of the saved setup and relevant program identities. A
    /// shared room also binds the agreed ZIP and layout in this field.
    pub setup_hash: String,
    /// The game seed (the setup's).
    pub seed: u32,
    /// The slot table, slot 0 first.
    pub slots: Vec<Slot>,
    /// The lockstep parameters.
    pub params: Params,
}

/// A start value that differs between two peers.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Field {
    /// The wire format's version.
    Protocol,
    /// The engine build.
    Build,
    /// The rules hash.
    RulesHash,
    /// The shared ZIP or generated layout.
    Content,
    /// The map hash.
    MapHash,
    /// The game seed.
    Seed,
    /// The slot table.
    Slots,
    /// The rest of the game setup.
    Setup,
    /// The lockstep parameters.
    Params,
    /// The sender claims a slot that is not a person's slot of the table, or
    /// is ours.
    Slot,
}

impl Field {
    /// The field's name, for messages.
    pub fn name(self) -> &'static str {
        match self {
            Field::Protocol => "protocol version",
            Field::Build => "build",
            Field::RulesHash => "rules hash",
            Field::Content => "shared content",
            Field::MapHash => "map hash",
            Field::Seed => "seed",
            Field::Slots => "slot table",
            Field::Setup => "game setup",
            Field::Params => "lockstep parameters",
            Field::Slot => "slot",
        }
    }
}

impl std::fmt::Display for Field {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// The 64-bit FNV-1a hash of a map file, as `map-` and 16 hexadecimal
/// digits: the map's name in replays and the start values, so that no map
/// is named by its title (our own identifier). The client names its maps by
/// it (`game::session`), and the desync tool finds a report's map by it.
pub fn content_hash(bytes: &[u8]) -> String {
    // nocite: FNV-1a 64-bit offset basis and prime (a public hash, our own identifier choice)
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    format!("map-{h:016x}")
}

/// The SHA-256 of the saved setup alone. Path reports already bind the
/// actual strategy in their snapshot, which may use a local Lua file.
pub fn setup_hash(setup: &GameSetup) -> String {
    fingerprint(setup, None, &ModOptions::default(), None)
}

/// Path report identity, including any immutable inputs outside GameSetup.
pub fn replay_setup_hash(replay: &Replay) -> String {
    fingerprint(
        &replay.setup,
        None,
        &replay.mod_options,
        replay.mission.as_ref(),
    )
}

fn fingerprint(
    setup: &GameSetup,
    program: Option<&lua::Program>,
    options: &ModOptions,
    mission: Option<&MissionKey>,
) -> String {
    let mut hash = Sha256::new();
    hash.update(postcard::to_allocvec(setup).expect("a setup serializes"));
    if let Some(program) = program {
        hash.update(program.digest());
    }
    finish_setup_hash(hash, options, mission)
}

// Keep the original byte stream for games without options or mission binding.
fn finish_setup_hash(
    mut hash: Sha256,
    options: &ModOptions,
    mission: Option<&MissionKey>,
) -> String {
    if !options.is_empty() {
        hash.update(b"glasnost setup mod options v1");
        hash.update(postcard::to_allocvec(options).expect("mod options serialize"));
    }
    if let Some(key) = mission {
        // nocite: design #631 domain-separated mission setup hash suffix
        hash.update(b"glasnost setup mission v1");
        hash.update(key.digest());
    }
    crate::sim::hex(&hash.finalize().into())
}

/// The slot table of a setup: one slot per player house, in house order,
/// a computer slot for each AI house (`HouseSetup::ai`), a person's slot for
/// the others.
pub fn slots_of(setup: &GameSetup) -> Vec<Slot> {
    setup
        .houses
        .iter()
        .enumerate()
        .filter(|(_, h)| h.role == HouseRole::Player)
        .map(|(i, h)| Slot {
            house: i as u8,
            kind: if h.ai {
                SlotKind::Computer
            } else {
                SlotKind::Human
            },
        })
        .collect()
}

impl StartInfo {
    /// The start values of a game: the seed, the slot table and the setup
    /// hash come from `setup`.
    pub fn new(
        build: &str,
        rules_hash: &str,
        map_hash: &str,
        setup: &GameSetup,
        params: Params,
    ) -> Self {
        Self::for_setup(
            build,
            rules_hash,
            map_hash,
            setup,
            params,
            &ModOptions::default(),
            None,
            None,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn for_setup(
        build: &str,
        rules_hash: &str,
        map_hash: &str,
        setup: &GameSetup,
        params: Params,
        options: &ModOptions,
        mission: Option<&MissionKey>,
        shared: Option<(crate::lobby::content::ContentId, &str)>,
    ) -> Self {
        let slots = slots_of(setup);
        let setup_hash = if let Some((id, replay_identity)) = shared {
            let mut hash = Sha256::new();
            hash.update(b"glasnost shared setup v1");
            hash.update(id);
            hash.update(postcard::to_allocvec(setup).expect("a setup serializes"));
            hash.update(replay_identity);
            finish_setup_hash(hash, options, mission)
        } else {
            let program = slots
                .iter()
                .any(|slot| {
                    slot.kind == SlotKind::Computer
                        && setup.ai_seat(usize::from(slot.house)).script == lua::ID
                })
                .then(lua::Program::bundled);
            fingerprint(setup, program.as_ref(), options, mission)
        };
        Self {
            build: build.to_owned(),
            rules_hash: rules_hash.to_owned(),
            map_hash: map_hash.to_owned(),
            setup_hash,
            seed: setup.seed,
            slots,
            params: params.sane(),
        }
    }

    /// The handshake for a loaded game. An accepted room binds the exact
    /// content and the actual replay identity (including any Lua opponent,
    /// its map summary and the ordered gameplay programs and subscriptions).
    /// Ordinary games keep their existing setup fingerprint.
    pub fn for_game(
        build: &str,
        game: &glasnost_ai::game::Game,
        map_hash: &str,
        params: Params,
        content: Option<crate::lobby::content::ContentId>,
    ) -> Self {
        let replay = game.replay();
        Self::for_setup(
            build,
            &game.world.rules().hash,
            map_hash,
            &replay.setup,
            params,
            &replay.mod_options,
            replay.mission.as_ref(),
            content.map(|id| (id, replay.rules_hash.as_str())),
        )
    }

    /// Canonical co-op mission match digest shared across every peer (`#631` R5).
    ///
    /// Binds the Hub-generated game `instance`, agreed room `content` ID,
    /// authoritative `seed`, and the canonical [`StartInfo`] fields while
    /// excluding local seat indices and private rejoin tickets.
    // nocite: design #631 domain-separated co-op mission match digest
    pub fn mission_match_digest(
        &self,
        instance: [u8; 16],
        content: crate::lobby::content::ContentId,
        seed: u32,
    ) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"glasnost mission match v1\0");
        h.update(instance);
        h.update(content);
        h.update(seed.to_le_bytes());
        h.update(postcard::to_allocvec(self).expect("start info serializes"));
        h.finalize().into()
    }

    /// Call once for a fresh offer with a layout binding, including when
    /// an installed row has the same bytes and name as the offered layout.
    pub fn bind_layout_selection(&mut self, selected: bool) {
        let mut hash = Sha256::new();
        hash.update(b"glasnost setup layout selection v1");
        hash.update(&self.setup_hash);
        hash.update([u8::from(selected)]);
        self.setup_hash = crate::sim::hex(&hash.finalize().into());
    }

    /// The first field in which `other` differs from these values, in the
    /// order of [`Field`].
    pub fn mismatch(&self, other: &StartInfo) -> Option<Field> {
        if self.build != other.build {
            Some(Field::Build)
        } else if self.rules_hash != other.rules_hash {
            Some(Field::RulesHash)
        } else if self.map_hash != other.map_hash {
            Some(Field::MapHash)
        } else if self.seed != other.seed {
            Some(Field::Seed)
        } else if self.slots != other.slots {
            Some(Field::Slots)
        } else if self.setup_hash != other.setup_hash {
            Some(Field::Setup)
        } else if self.params != other.params {
            Some(Field::Params)
        } else {
            None
        }
    }

    /// Whether `slot` is a person's slot of the table.
    pub fn is_human(&self, slot: u8) -> bool {
        self.slots
            .get(usize::from(slot))
            .is_some_and(|s| s.kind == SlotKind::Human)
    }
}
