//! Local and shared skirmish mods, independent of AI players. The game calls
//! these programs only at tick boundaries. See docs/dev/lua-gameplay.md.

pub mod memory;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_mod_actions;
#[cfg(test)]
mod tests_v2;
mod vm;

use std::sync::{Arc, LazyLock};

use glasnost_sim::gameplay::{ApplyCtx, EventKind, Events, Interests};
use glasnost_sim::mission::MissionRuntimeMeta;
use glasnost_sim::mod_options::ModOptions;
use glasnost_sim::save::{Replay, SaveError};
use glasnost_sim::tick::ticks_run;
use glasnost_sim::world::World;
use moonseed::CompiledChunk;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use crate::lua_host::VmFault;
use crate::lua_host::{Locations, Source};
pub use memory::{GameplayMemory, MemKey, MemValue};
pub use vm::Fault;

/// Upper bound on the number of programs in a selected ZIP.
pub const MAX_SCRIPTS: usize = 4; // nocite: design: gameplay budget per match
/// Gameplay v1 compatibility version (`game.version`).
pub const VERSION: i32 = 1; // nocite: design: gameplay interface
/// Expanded gameplay API version (`game.api_version`).
pub const API_VERSION: i32 = 2; // nocite: design: gameplay v2 API level
// nocite: design: gameplay program identity in local replays
pub(crate) const REPLAY_TAG: &str = ":gameplay:";

// nocite: design: per-script save byte limit covering maximum weighted v1 or v2 GameplayMemory + digest + fault + PRNG
const RESTORE_BYTES_PER_SCRIPT: usize = 28 * 1024;
const RESTORE_OVERHEAD_BYTES: usize = 64; // nocite: design: ScriptsExt framing overhead

/// Whether replay tools must have the original local gameplay programs.
/// The game verifies the full identity before executing any program.
pub fn required_by(replay: &Replay) -> bool {
    replay.rules_hash.contains(REPLAY_TAG)
}

const API: &str = include_str!("api.lua"); // nocite: design: gameplay v1 helpers
const EXT_API: &str = include_str!("api_ext.lua"); // nocite: design: gameplay v2 helpers
// nocite: design: #634 gameplay HUD helpers
const HUD_API: &str = include_str!("api_hud.lua");
// nocite: design #631 gameplay mission helpers
const MISSION_API: &str = include_str!("api_mission.lua");
// nocite: design: immutable helper bytecode
static PRELUDE: LazyLock<CompiledChunk> =
    LazyLock::new(|| glasnost_lua::compile(API, b"=api").expect("checked gameplay API"));
// nocite: design: immutable v2 helper bytecode
static EXT_PRELUDE: LazyLock<CompiledChunk> =
    LazyLock::new(|| glasnost_lua::compile(EXT_API, b"=api_ext").expect("checked gameplay v2 API"));
// nocite: design: #634 immutable HUD helper bytecode
static HUD_PRELUDE: LazyLock<CompiledChunk> = LazyLock::new(|| {
    glasnost_lua::compile(HUD_API, b"=api_hud").expect("checked gameplay HUD API")
});
// nocite: design #631 immutable mission helper bytecode
static MISSION_PRELUDE: LazyLock<CompiledChunk> = LazyLock::new(|| {
    glasnost_lua::compile(MISSION_API, b"=api_mission").expect("checked gameplay mission API")
});

/// Optional v2 manifest options for a gameplay script.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ProgramOptions {
    /// Explicit API version (`Some(1)` enforces legacy v1; `Some(2)` enables v2
    /// even when only v1 events/timers are subscribed; `None` defaults to v2
    /// whenever any v2 event or v2 option is used, else legacy v1).
    pub api_version: Option<i32>,
    /// Populate `game.buildings` (bounded up to 256 buildings) on every batch.
    pub buildings: bool,
    /// Populate `game.houses` on every batch.
    pub houses: bool,
    /// Suppress default elimination checks so scripts control match outcome.
    pub override_victory: bool,
    /// Enable declarative mod HUD widgets and world-space indicators (v2, #634).
    pub hud: bool,
}

impl ProgramOptions {
    /// Opt into gameplay API v2 without enabling eager rosters or victory override.
    pub fn v2() -> Self {
        Self {
            api_version: Some(API_VERSION),
            ..Self::default()
        }
    }

    fn has_v2_options(self) -> bool {
        self.buildings || self.houses || self.override_victory || self.hud
    }
}

/// An immutable program compiled from explicitly supplied, local source.
#[derive(Clone, Debug)]
pub struct Program {
    chunk: Arc<CompiledChunk>,
    lines: Locations,
    start: bool,
    interests: Interests,
    every: Option<u32>,
    units: bool,
    buildings: bool,
    houses: bool,
    override_victory: bool,
    hud: bool,
    v2: bool,
    mission: Option<Arc<MissionRuntimeMeta>>,
    digest: [u8; 32], // nocite: SHA-256
}

impl Program {
    /// Validate subscriptions and compile without executing any code (v1 signature).
    pub fn compile(
        source: &str,
        events: &[&str],
        every: Option<u32>,
        units: bool,
    ) -> Result<Self, String> {
        Self::compile_with(source, events, every, units, ProgramOptions::default())
    }

    /// Validate subscriptions and manifest options and compile without executing any code.
    pub fn compile_with(
        source: &str,
        events: &[&str],
        every: Option<u32>,
        units: bool,
        options: ProgramOptions,
    ) -> Result<Self, String> {
        Self::compile_source(Source::Plain(source), events, every, units, options)
    }

    /// Validate subscriptions and compile one script with its resolved modules.
    pub fn compile_linked(
        plan: &glasnost_lua::LinkPlan,
        events: &[&str],
        every: Option<u32>,
        units: bool,
        options: ProgramOptions,
    ) -> Result<Self, String> {
        Self::compile_source(Source::Linked(plan), events, every, units, options)
    }

    fn compile_source(
        source: Source<'_>,
        events: &[&str],
        every: Option<u32>,
        units: bool,
        options: ProgramOptions,
    ) -> Result<Self, String> {
        if events.is_empty() && every.is_none() {
            return Err("Declare events or a timer with every".into());
        }
        let max_events = EventKind::ALL.len() + 1; // nocite: design: start plus simulation facts
        if events.len() > max_events {
            return Err(format!("Use at most {max_events} gameplay events"));
        }
        // nocite: design: range of the manifest timer field
        if every.is_some_and(|n| !(1..=1_000_000).contains(&n)) {
            return Err("Use every between 1 and 1000000 ticks".into());
        }
        let mut start = false;
        let mut interests = Interests::default();
        for &name in events {
            let fresh = if name == "start" {
                !std::mem::replace(&mut start, true)
            } else {
                let kind = EventKind::ALL
                    .into_iter()
                    .find(|k| k.name() == name)
                    .ok_or_else(|| {
                        let names = EventKind::ALL.map(EventKind::name).join(", ");
                        format!("Unknown gameplay event (expected start, {names})")
                    })?;
                interests.add(kind)
            };
            if !fresh {
                return Err("Duplicate gameplay event".into());
            }
        }
        let needs_v2 = options.has_v2_options() || interests.has_v2();
        let v2 = match options.api_version {
            None => needs_v2,
            Some(VERSION) => {
                if needs_v2 {
                    return Err("Gameplay api_version 1 cannot use v2 events or options".into());
                }
                false
            }
            Some(API_VERSION) => true,
            Some(_) => return Err("Unknown gameplay api_version (expected 1 or 2)".into()),
        };
        let mut hash = source.hasher();
        hash.update(b"glasnost-gameplay\0");
        hash.update(VERSION.to_le_bytes());
        hash.update([u8::from(start), u8::from(units)]);
        hash.update(EventKind::V1.map(|k| u8::from(interests.contains(k))));
        hash.update(every.unwrap_or(0).to_le_bytes());
        hash.update((API.len() as u32).to_le_bytes());
        hash.update(API);
        let (chunk, lines) = source.compile(b"=gameplay", &mut hash)?;
        if v2 {
            // Bind the full v2 execution environment (`API_VERSION`, `EXT_API`,
            // v2 subscriptions, and manifest options) whenever v2 is active.
            hash.update(b"\0v2\0");
            hash.update(API_VERSION.to_le_bytes());
            hash.update([
                u8::from(options.buildings),
                u8::from(options.houses),
                u8::from(options.override_victory),
            ]);
            hash.update(EventKind::V2.map(|k| u8::from(interests.contains(k))));
            hash.update((EXT_API.len() as u32).to_le_bytes());
            hash.update(EXT_API);
            // nocite: design: #632 preserve the exact original v2 digest for non-listeners.
            if interests.contains(EventKind::ModAction) {
                hash.update(b"\0glasnost-gameplay-mod_action\0");
            }
            // nocite: design: #634 preserve exact v1/v2/mod_action digests when hud is false.
            if options.hud {
                hash.update(b"\0glasnost-gameplay-hud\0");
                hash.update((HUD_API.len() as u32).to_le_bytes());
                hash.update(HUD_API);
            }
        }
        Ok(Self {
            chunk,
            lines,
            start,
            interests,
            every,
            units,
            buildings: options.buildings,
            houses: options.houses,
            override_victory: options.override_victory,
            hud: options.hud,
            v2,
            mission: None,
            digest: hash.finalize().into(),
        })
    }

    /// Return an immutable clone bound once to a validated campaign mission
    /// (`#631`). Requires `api_version == 2`, `hud == true`, and the `start`
    /// event. Legacy non-mission program digests remain completely unchanged.
    // nocite: design #631 domain-separated mission controller identity
    pub fn bind_mission(&self, meta: &MissionRuntimeMeta) -> Result<Self, String> {
        if self.mission.is_some() {
            return Err("gameplay program is already bound to a mission".into());
        }
        if !self.v2 || !self.hud || !self.start {
            return Err(
                "mission controller must declare api_version 2, hud = true, and the start event"
                    .into(),
            );
        }
        meta.validate()?;
        let mut hash = Sha256::new();
        hash.update(b"glasnost-mission-program-v1\0");
        hash.update(self.digest);
        hash.update((MISSION_API.len() as u32).to_le_bytes());
        hash.update(MISSION_API);
        let meta_bytes = meta.canonical_bytes();
        hash.update((meta_bytes.len() as u32).to_le_bytes());
        hash.update(&meta_bytes);
        Ok(Self {
            mission: Some(Arc::new(meta.clone())),
            digest: hash.finalize().into(),
            ..self.clone()
        })
    }

    /// Identity of the API, exact source, subscriptions, timer and manifest options.
    // nocite: SHA-256
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    /// Whether this program subscribes to the opening `start` event.
    pub fn has_start_event(&self) -> bool {
        self.start
    }

    /// Bound campaign mission runtime metadata, if this is a mission controller.
    pub fn mission_meta(&self) -> Option<&MissionRuntimeMeta> {
        self.mission.as_deref()
    }

    /// The gameplay API version active for this program (`1` or `2`).
    pub fn api_version(&self) -> i32 {
        if self.v2 { API_VERSION } else { VERSION }
    }

    /// Whether this program declares the `mod_action` broadcast subscription.
    pub fn subscribes_mod_action(&self) -> bool {
        self.interests.contains(EventKind::ModAction)
    }

    /// Whether this program overrides default victory/elimination checks.
    pub fn override_victory(&self) -> bool {
        self.override_victory
    }

    /// Whether this program opts into declarative mod HUD widgets (#634).
    pub fn hud(&self) -> bool {
        self.hud
    }

    fn timer_due(&self, tick: i32) -> bool {
        tick > 0 && self.every.is_some_and(|n| (tick as u32).is_multiple_of(n))
    }
}

/// Only these values enter v1 saves or hashes. The timer phase and whether
/// start has run follow from the world's completed tick count.
#[derive(Serialize, Deserialize)]
struct State {
    digest: [u8; 32], // nocite: SHA-256
    memory: GameplayMemory,
    /// The batch's game.tick and the reason it stopped. A start fault
    /// belongs to tick zero even though the client sees it after step 1.
    fault: Option<(i32, Fault)>,
}

/// Optional trailing gameplay script state serialized only when at least one
/// script has touched extended state (e.g. PRNG), keeping v1 hashes unchanged.
// nocite: design: two 32-bit PRNG state lanes per script
#[derive(Serialize, Deserialize)]
struct ScriptsExt {
    prng: Vec<Option<[u32; 2]>>,
}

impl State {
    /// Only a successful invocation can commit memory or PRNG state. We cannot
    /// infer which sim events occurred, but we know when a batch was possible.
    // nocite: design: two 32-bit PRNG state lanes
    fn could_commit_at(&self, p: &Program, ticks: i32) -> bool {
        if ticks <= 0 {
            return false;
        }
        let listens = !p.interests.is_empty();
        let committed_through = match self.fault {
            Some((0, _)) => return false,
            Some((tick, _)) => tick - 1,
            None => ticks,
        };
        p.start
            || (listens && committed_through > 0)
            || p.every.is_some_and(|n| n <= committed_through as u32)
    }

    // nocite: design: two 32-bit PRNG state lanes
    fn valid_at(&self, p: &Program, ticks: i32, prng: Option<[u32; 2]>) -> bool {
        if self.digest != p.digest || ticks < 0 {
            return false;
        }
        if p.v2 {
            if !memory::valid_v2_memory(&self.memory) {
                return false;
            }
        } else if !memory::valid_v1_memory(&self.memory)
            || prng.is_some()
            || matches!(self.fault, Some((_, Fault::Budget | Fault::Query)))
        {
            return false;
        }
        if ticks == 0 {
            // Start runs inside the first step, never before it.
            return self.memory.is_empty() && self.fault.is_none() && prng.is_none();
        }
        let listens = !p.interests.is_empty();
        match self.fault {
            Some((0, _)) => return p.start && self.memory.is_empty() && prng.is_none(),
            Some((tick, _)) if !(1..=ticks).contains(&tick) || (!listens && !p.timer_due(tick)) => {
                return false;
            }
            Some(_) | None => {}
        }
        (self.memory.is_empty() && prng.is_none()) || self.could_commit_at(p, ticks)
    }
}

// nocite: design: SHA-256 digest (32 bytes) to two 32-bit PRNG lanes
fn derive_prng_seed(match_seed: u32, script_index: usize, digest: &[u8; 32]) -> [u32; 2] {
    let mut h = Sha256::new();
    h.update(b"glasnost-gameplay-prng\0");
    h.update(match_seed.to_le_bytes());
    h.update((script_index as u32).to_le_bytes());
    h.update(digest);
    let out = h.finalize();
    // nocite: design: first 8 bytes of SHA-256 split into two u32 PRNG lanes
    let s0 = u32::from_le_bytes([out[0], out[1], out[2], out[3]]);
    // nocite: design: bytes 4..8 of SHA-256 for second u32 PRNG lane
    let s1 = u32::from_le_bytes([out[4], out[5], out[6], out[7]]);
    [s0, s1]
}

/// The executable and transient parts are always reconstructed locally.
pub(crate) struct Scripts {
    programs: Vec<Program>,
    states: Vec<State>,
    // nocite: design: two 32-bit PRNG state lanes per script
    prng: Vec<Option<[u32; 2]>>,
    buffer: Option<Box<Events>>,
    // Local diagnostics only. A reload starts counting successful batches afresh.
    activations: [u64; MAX_SCRIPTS],
    /// Non-serialized per-script diagnostic detail for the recorded fault.
    fault_details: Vec<Option<String>>,
    pub notices: Vec<String>,
    /// Transient developer logs `(1-based script index, message)`, never serialized or hashed.
    pub logs: Vec<(usize, String)>,
}

impl Scripts {
    pub fn new(programs: &[Program]) -> Result<Self, SaveError> {
        if !(1..=MAX_SCRIPTS).contains(&programs.len()) {
            return Err(SaveError::Format(format!(
                "expected 1 to {MAX_SCRIPTS} gameplay scripts"
            )));
        }
        let mission_count = programs.iter().filter(|p| p.mission.is_some()).count();
        if mission_count > 0 && programs.len() != 1 {
            return Err(SaveError::Format(
                "mission controller must be the sole gameplay script".into(),
            ));
        }
        Ok(Self {
            programs: programs.to_vec(),
            states: programs
                .iter()
                .map(|p| State {
                    digest: p.digest,
                    memory: GameplayMemory::new(),
                    fault: None,
                })
                .collect(),
            prng: vec![None; programs.len()],
            buffer: None,
            activations: [0; MAX_SCRIPTS],
            fault_details: vec![None; programs.len()],
            notices: Vec::new(),
            logs: Vec::new(),
        })
    }

    /// The locally approved programs, never read from a save.
    pub(crate) fn programs(&self) -> &[Program] {
        &self.programs
    }

    /// Bound campaign mission runtime metadata when this script set is a
    /// single mission controller (`#631`).
    pub fn mission_meta(&self) -> Option<&MissionRuntimeMeta> {
        if self.programs.len() == 1 {
            self.programs[0].mission_meta()
        } else {
            None
        }
    }

    /// Whether the sole mission controller has recorded a fault (`#631`).
    pub fn controller_faulted(&self) -> bool {
        self.mission_meta().is_some() && self.states.first().is_some_and(|s| s.fault.is_some())
    }

    /// Whether any installed program overrides default victory/elimination checks.
    pub fn override_victory(&self) -> bool {
        self.programs.iter().any(Program::override_victory)
    }

    /// Whether any installed v2 program could have committed at least one
    /// successful action batch by completed tick count `ticks`.
    pub fn any_v2_could_commit(&self, ticks: i32) -> bool {
        self.programs
            .iter()
            .zip(&self.states)
            .any(|(p, st)| p.v2 && st.could_commit_at(p, ticks))
    }

    /// Whether any installed program uses gameplay API v2.
    pub fn has_v2(&self) -> bool {
        self.programs.iter().any(|p| p.v2)
    }

    /// Whether any installed program opts into declarative mod HUD widgets (#634).
    pub fn has_hud(&self) -> bool {
        self.programs.iter().any(|p| p.hud)
    }

    /// Bitmask of opted-in HUD publishers (`0..MAX_SCRIPTS`).
    pub fn hud_eligible_mask(&self) -> u8 {
        self.programs.iter().enumerate().fold(
            0u8,
            |mask, (i, p)| if p.hud { mask | (1u8 << i) } else { mask },
        )
    }

    /// Bitmask of opted-in HUD publishers that have not faulted.
    pub fn hud_active_mask(&self) -> u8 {
        self.programs
            .iter()
            .zip(&self.states)
            .enumerate()
            .fold(0u8, |mask, (i, (p, st))| {
                if p.hud && st.fault.is_none() {
                    mask | (1u8 << i)
                } else {
                    mask
                }
            })
    }

    /// Bitmask of opted-in HUD publishers subscribed to `EventKind::ModAction`.
    pub fn hud_subscriber_mask(&self) -> u8 {
        self.programs.iter().enumerate().fold(0u8, |mask, (i, p)| {
            if p.hud && p.subscribes_mod_action() {
                mask | (1u8 << i)
            } else {
                mask
            }
        })
    }

    /// Whether HUD publisher `index` could have committed a batch by `ticks`.
    pub fn publisher_could_commit(&self, index: usize, ticks: i32) -> bool {
        self.programs
            .get(index)
            .zip(self.states.get(index))
            .is_some_and(|(p, st)| p.hud && st.could_commit_at(p, ticks))
    }

    /// Whether any opted-in HUD publisher could have committed a batch by `ticks`.
    pub fn any_hud_could_commit(&self, ticks: i32) -> bool {
        self.programs
            .iter()
            .zip(&self.states)
            .any(|(p, st)| p.hud && st.could_commit_at(p, ticks))
    }

    /// Whether any subscribed HUD publisher could have published a choice card by `ticks`.
    pub fn any_hud_choice_could_commit(&self, ticks: i32) -> bool {
        self.programs
            .iter()
            .zip(&self.states)
            .any(|(p, st)| p.hud && p.subscribes_mod_action() && st.could_commit_at(p, ticks))
    }

    /// Configured listeners, including programs that faulted before a save.
    /// Only active programs contribute to the tick's actual interests.
    pub fn subscribes_mod_action(&self) -> bool {
        self.programs.iter().any(Program::subscribes_mod_action)
    }

    /// Whether any script has touched extended state requiring `SCRIPTED_EXT_FORMAT`.
    pub fn has_ext_state(&self) -> bool {
        self.prng.iter().any(Option::is_some)
    }

    /// The fixed-size digests in manifest order bind all program inputs.
    // nocite: SHA-256
    pub fn identity(&self) -> [u8; 32] {
        let mut hash = Sha256::new();
        for p in &self.programs {
            hash.update(p.digest);
        }
        hash.finalize().into()
    }

    pub fn encode(&self, out: Vec<u8>) -> Vec<u8> {
        let out = postcard::to_extend(&self.states, out).expect("gameplay state serializes");
        if self.has_ext_state() {
            let ext = ScriptsExt {
                prng: self.prng.clone(),
            };
            postcard::to_extend(&ext, out).expect("gameplay ext state serializes")
        } else {
            out
        }
    }

    pub fn restore(
        programs: &[Program],
        bytes: &[u8],
        ticks: i32,
        has_ext: bool,
    ) -> Result<Self, SaveError> {
        let mut scripts = Self::new(programs)?;
        let invalid = || SaveError::Format("missing, changed or invalid gameplay scripts".into());
        let max_bytes = programs
            .len()
            .saturating_mul(RESTORE_BYTES_PER_SCRIPT)
            .saturating_add(RESTORE_OVERHEAD_BYTES);
        if bytes.len() > max_bytes {
            return Err(invalid());
        }
        let (states, tail): (Vec<State>, _) =
            postcard::take_from_bytes(bytes).map_err(|_| invalid())?;
        scripts.states = states;
        if has_ext {
            let (ext, rest): (ScriptsExt, _) =
                postcard::take_from_bytes(tail).map_err(|_| invalid())?;
            if !rest.is_empty() || ext.prng.len() != programs.len() {
                return Err(invalid());
            }
            scripts.prng = ext.prng;
        } else if !tail.is_empty() {
            return Err(invalid());
        }
        if scripts.states.len() != programs.len()
            || scripts.has_ext_state() != has_ext
            || scripts
                .states
                .iter()
                .zip(programs)
                .zip(&scripts.prng)
                .any(|((s, p), &prng)| !s.valid_at(p, ticks, prng))
            || scripts.encode(Vec::new()) != bytes
        {
            return Err(invalid());
        }
        Ok(scripts)
    }

    pub fn faults(&self) -> impl Iterator<Item = (usize, i32, Fault)> + '_ {
        self.states
            .iter()
            .enumerate()
            .filter_map(|(i, s)| s.fault.map(|(tick, fault)| (i + 1, tick, fault)))
    }

    /// Optional non-serialized diagnostic detail for 1-based script `index`.
    pub fn fault_detail(&self, index: usize) -> Option<&str> {
        index
            .checked_sub(1)
            .and_then(|i| self.fault_details.get(i))
            .and_then(|d| d.as_deref())
    }

    pub fn fault_location(&self, index: usize) -> Option<String> {
        let i = index.checked_sub(1)?;
        let (_, Fault::Vm(VmFault::Runtime(Some(line)))) = self.states.get(i)?.fault? else {
            return None;
        };
        self.programs[i].lines.location(line)
    }

    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn activations(&self) -> &[u64] {
        &self.activations[..self.len()]
    }

    pub fn before_tick(&mut self, w: &mut World, seed: u32, options: &ModOptions) {
        self.notices.clear();
        if ticks_run(w) == 0 {
            self.dispatch(w, None, true, seed, options);
        }
        let mut interests = Interests::default();
        for (program, state) in self.programs.iter().zip(&self.states) {
            if state.fault.is_none() {
                interests.include(program.interests);
            }
        }
        if !interests.is_empty() {
            let mut events = self.buffer.take().unwrap_or_default();
            events.begin(interests);
            w.gameplay_events = Some(events);
        }
    }

    pub fn after_tick(&mut self, w: &mut World, seed: u32, options: &ModOptions) {
        let events = w.gameplay_events.take();
        self.dispatch(w, events.as_deref(), false, seed, options);
        self.buffer = events;
    }

    fn dispatch(
        &mut self,
        w: &mut World,
        facts: Option<&Events>,
        start: bool,
        seed: u32,
        options: &ModOptions,
    ) {
        let tick = ticks_run(w);
        let mut mutated = false;
        for index in 0..self.programs.len() {
            if self.states[index].fault.is_some() {
                continue;
            }
            let program = &self.programs[index];
            let timed = program.timer_due(tick);
            let count = facts.map_or(0, |f| f.count(program.interests));
            if !(start && program.start || timed || count > 0) {
                continue;
            }
            let batch = vm::Batch {
                options,
                tick,
                start,
                timed,
                facts,
                count,
                publisher_index: index,
            };
            let prng_seed = derive_prng_seed(seed, index, &program.digest);
            let prior_prng = self.prng[index];
            match vm::run(
                w,
                program,
                batch,
                &self.states[index].memory,
                prng_seed,
                prior_prng,
            ) {
                Ok(out) => {
                    let had_actions = !out.actions.is_empty();
                    if had_actions {
                        mutated = true;
                        if program.v2 {
                            w.activate_object_cap();
                        }
                        let mut ctx = ApplyCtx::default();
                        for action in out.actions {
                            action.apply(w, &mut ctx);
                        }
                    }
                    let had_hud = if let Some(staged) = out.hud {
                        glasnost_sim::mod_hud::commit_batch(w, staged);
                        true
                    } else {
                        false
                    };
                    // Prune dangling unit/cell/choice HUD references after any
                    // script batch that mutated the world (even non-HUD scripts).
                    if w.mod_hud.is_some() && had_actions && !had_hud {
                        glasnost_sim::mod_hud::prune(w);
                    }
                    self.states[index].memory = out.memory;
                    self.prng[index] = out.prng;
                    self.activations[index] += 1;
                    if let Some(text) = out.notice {
                        self.notices.push(text);
                    }
                    let room = crate::lua_host::RETAINED_LOG_LIMIT.saturating_sub(self.logs.len());
                    for line in out.logs.into_iter().take(room) {
                        self.logs.push((index + 1, line));
                    }
                }
                Err((fault, detail)) => {
                    self.states[index].fault = Some((tick, fault));
                    if let Some(slot) = self.fault_details.get_mut(index) {
                        *slot = detail;
                    }
                    if program.hud {
                        glasnost_sim::mod_hud::fault_publisher(w, index as u8);
                    }
                }
            }
        }
        if mutated {
            // Keep derived reach/region tables up to date after scripted
            // spawns, removals, or terrain/overlay edits so AI and targeting
            // never read stale regions or desync against save/load.
            glasnost_sim::regions::ensure(w);
        }
    }
}
