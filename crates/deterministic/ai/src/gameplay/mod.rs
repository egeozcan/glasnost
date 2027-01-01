//! Local and shared skirmish mods, independent of AI players. The game calls these
//! programs only at tick boundaries. See docs/dev/lua-gameplay.md.

#[cfg(test)]
mod tests;
mod vm;

use std::sync::{Arc, LazyLock};

use glasnost_sim::gameplay::{EventKind, Events, Interests};
use glasnost_sim::save::{Replay, SaveError};
use glasnost_sim::tick::ticks_run;
use glasnost_sim::world::World;
use moonseed::CompiledChunk;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

pub use crate::lua_host::VmFault;
use crate::lua_host::{Memory, valid_memory};
pub use vm::Fault;

/// Upper bound on the number of programs in a selected ZIP.
pub const MAX_SCRIPTS: usize = 4; // nocite: design: gameplay budget per match
/// Gameplay API version.
pub const VERSION: i32 = 1; // nocite: design: gameplay interface
// nocite: design: gameplay program identity in local replays
pub(crate) const REPLAY_TAG: &str = ":gameplay:";

/// Whether replay tools must have the original local gameplay programs.
/// The game verifies the full identity before executing any program.
pub fn required_by(replay: &Replay) -> bool {
    replay.rules_hash.contains(REPLAY_TAG)
}

const API: &str = include_str!("api.lua"); // nocite: design: gameplay helpers
// nocite: design: immutable helper bytecode
static PRELUDE: LazyLock<CompiledChunk> =
    LazyLock::new(|| glasnost_lua::compile(API, b"=api").expect("checked gameplay API"));

/// An immutable program compiled from explicitly supplied, local source.
#[derive(Clone, Debug)]
pub struct Program {
    chunk: Arc<CompiledChunk>,
    start: bool,
    interests: Interests,
    every: Option<u32>,
    units: bool,
    digest: [u8; 32], // nocite: SHA-256
}

impl Program {
    /// Validate subscriptions and compile without executing any code. The
    /// optional interval is in completed simulation ticks. Set `units` to
    /// request the bounded roster in addition to the event subjects.
    pub fn compile(
        source: &str,
        events: &[&str],
        every: Option<u32>,
        units: bool,
    ) -> Result<Self, String> {
        if events.is_empty() && every.is_none() {
            return Err("Declare events or a timer with every".into());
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
                    .ok_or("Expected start, entered, captured, damaged or destroyed")?;
                interests.add(kind)
            };
            if !fresh {
                return Err("Duplicate gameplay event".into());
            }
        }
        let chunk = Arc::new(glasnost_lua::compile(source, b"=gameplay")?);
        let mut hash = Sha256::new();
        hash.update(b"glasnost-gameplay\0");
        hash.update(VERSION.to_le_bytes());
        hash.update([u8::from(start), u8::from(units)]);
        hash.update(EventKind::ALL.map(|k| u8::from(interests.contains(k))));
        hash.update(every.unwrap_or(0).to_le_bytes());
        hash.update((API.len() as u32).to_le_bytes());
        hash.update(API);
        hash.update(source);
        Ok(Self {
            chunk,
            start,
            interests,
            every,
            units,
            digest: hash.finalize().into(),
        })
    }

    /// Identity of the API, exact source, subscriptions, timer and roster option.
    // nocite: SHA-256
    pub fn digest(&self) -> &[u8; 32] {
        &self.digest
    }

    fn timer_due(&self, tick: i32) -> bool {
        tick > 0 && self.every.is_some_and(|n| (tick as u32).is_multiple_of(n))
    }
}

/// Only these values enter saves or hashes. The timer phase and whether
/// start has run follow from the world's completed tick count.
#[derive(Serialize, Deserialize)]
struct State {
    digest: [u8; 32], // nocite: SHA-256
    memory: Memory,
    /// The batch's game.tick and the reason it stopped. A start fault
    /// belongs to tick zero even though the client sees it after step 1.
    fault: Option<(i32, Fault)>,
}

impl State {
    /// Only a successful invocation can commit memory. We cannot infer
    /// which unit events occurred, but we know when a batch was possible.
    fn valid_at(&self, p: &Program, ticks: i32) -> bool {
        if self.digest != p.digest || !valid_memory(&self.memory) || ticks < 0 {
            return false;
        }
        if ticks == 0 {
            // Start runs inside the first step, never before it.
            return self.memory.is_empty() && self.fault.is_none();
        }
        let listens = !p.interests.is_empty();
        let committed_through = match self.fault {
            Some((0, _)) => return p.start && self.memory.is_empty(),
            Some((tick, _)) => {
                if !(1..=ticks).contains(&tick) || (!listens && !p.timer_due(tick)) {
                    return false;
                }
                tick - 1
            }
            None => ticks,
        };
        self.memory.is_empty()
            || p.start
            || (listens && committed_through > 0)
            || p.every.is_some_and(|n| n <= committed_through as u32)
    }
}

/// The executable and transient parts are always reconstructed locally.
pub(crate) struct Scripts {
    programs: Vec<Program>,
    states: Vec<State>,
    buffer: Option<Box<Events>>,
    // Local diagnostics only. A reload starts counting successful batches afresh.
    activations: [u64; MAX_SCRIPTS],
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
        Ok(Self {
            programs: programs.to_vec(),
            states: programs
                .iter()
                .map(|p| State {
                    digest: p.digest,
                    memory: Memory::new(),
                    fault: None,
                })
                .collect(),
            buffer: None,
            activations: [0; MAX_SCRIPTS],
            notices: Vec::new(),
            logs: Vec::new(),
        })
    }

    /// The locally approved programs, never read from a save.
    pub(crate) fn programs(&self) -> &[Program] {
        &self.programs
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
        postcard::to_extend(&self.states, out).expect("gameplay state serializes")
    }

    pub fn restore(programs: &[Program], bytes: &[u8], ticks: i32) -> Result<Self, SaveError> {
        let mut scripts = Self::new(programs)?;
        let invalid = || SaveError::Format("missing, changed or invalid gameplay scripts".into());
        // nocite: design: 64 pairs of 128-byte strings plus tags, lengths and digest
        if bytes.len() > programs.len() * 18 * 1024 {
            return Err(invalid());
        }
        scripts.states = postcard::from_bytes(bytes).map_err(|_| invalid())?;
        if scripts.states.len() != programs.len()
            || scripts
                .states
                .iter()
                .zip(programs)
                .any(|(s, p)| !s.valid_at(p, ticks))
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

    pub fn len(&self) -> usize {
        self.states.len()
    }

    pub fn activations(&self) -> &[u64] {
        &self.activations[..self.len()]
    }

    pub fn before_tick(&mut self, w: &mut World) {
        self.notices.clear();
        if ticks_run(w) == 0 {
            self.dispatch(w, None, true);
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

    pub fn after_tick(&mut self, w: &mut World) {
        let events = w.gameplay_events.take();
        self.dispatch(w, events.as_deref(), false);
        self.buffer = events;
    }

    fn dispatch(&mut self, w: &mut World, facts: Option<&Events>, start: bool) {
        let tick = ticks_run(w);
        for (index, (program, state)) in self.programs.iter().zip(&mut self.states).enumerate() {
            if state.fault.is_some() {
                continue;
            }
            let timed = program.timer_due(tick);
            let count = facts.map_or(0, |f| f.count(program.interests));
            if !(start && program.start || timed || count > 0) {
                continue;
            }
            let batch = vm::Batch {
                tick,
                start,
                timed,
                facts,
                count,
            };
            match vm::run(w, program, batch, &state.memory) {
                Ok(out) => {
                    // The whole batch was validated against this snapshot.
                    // None of these operations can remove a unit.
                    for (id, change) in out.changes {
                        change.apply(w, id);
                    }
                    state.memory = out.memory;
                    self.activations[index] += 1;
                    if let Some(text) = out.notice {
                        self.notices.push(text);
                    }
                    let room = crate::lua_host::RETAINED_LOG_LIMIT.saturating_sub(self.logs.len());
                    for line in out.logs.into_iter().take(room) {
                        self.logs.push((index + 1, line));
                    }
                }
                Err(fault) => state.fault = Some((tick, fault)),
            }
        }
    }
}
