//! A fresh, bounded Lua invocation for either gameplay or a player strategy.
//! Each host installs its own capability tables and decodes its private queue.

use moonseed::{
    CompiledChunk, Config, Journal, MemoryErrorPolicy, Runtime, StepOutcome, Table,
    TerminationReason, Value,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

const FUEL: u64 = 200_000; // nocite: design: shared Lua host, work per invocation
const FIELDS: usize = 64; // nocite: design: shared Lua host, persistent state bound
const TEXT: usize = 128; // nocite: design: shared Lua host, byte limit per key or value

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum Scalar {
    Int(i64),
    Bool(bool),
    Text(String),
}

pub(super) type Memory = BTreeMap<String, Scalar>;

/// Recheck the per-decision limits when memory comes from a saved game.
pub(super) fn valid_memory(memory: &Memory) -> bool {
    memory.len() <= FIELDS
        && memory
            .iter()
            .all(|(k, v)| k.len() <= TEXT && !matches!(v, Scalar::Text(s) if s.len() > TEXT))
}

/// Failure shared by the integer Lua hosts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum VmFault {
    /// Instruction budget exhausted.
    Fuel,
    /// VM capacity exceeded.
    Memory,
    /// Invalid or oversized persistent state.
    State,
    /// An uncaught Lua error and, if available, its source line.
    Runtime(Option<u32>),
}

impl From<moonseed::Error> for VmFault {
    fn from(_: moonseed::Error) -> Self {
        Self::Memory
    }
}

impl fmt::Display for VmFault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Fuel => "instruction limit exceeded",
            Self::Memory => "VM memory limit exceeded",
            Self::State => "invalid memory (use up to 64 short string keys and scalar values)",
            Self::Runtime(None) => "Lua runtime error",
            Self::Runtime(Some(line)) => return write!(f, "Lua runtime error at line {line}"),
        })
    }
}

pub(crate) struct Invocation {
    pub rt: Runtime,
    pub queue: Table,
    state: Table,
}

impl Invocation {
    pub fn new(
        prelude: &CompiledChunk,
        queue_name: &str,
        memory: &Memory,
    ) -> Result<Self, VmFault> {
        // nocite: design: Lua host, independent VM quotas per invocation, no libraries or host callbacks
        let mut config = Config::default();
        config.fuel_limit = Some(FUEL);
        config.max_objects = 32_768; // nocite: design: Lua host, per-call Lua budget
        config.max_stack_slots = 4096; // nocite: design: Lua host, per-call Lua budget
        config.max_logical_heap = 8 * 1024 * 1024; // nocite: design: Lua host, per-call Lua budget
        config.max_string_bytes = 16 * 1024; // nocite: design: Lua host, per-call Lua budget
        let mut rt = Runtime::builder()
            .config(config)
            .memory_error_policy(MemoryErrorPolicy::Terminal)
            .build()?;
        let globals = rt.globals();
        let queue = rt.create_table()?;
        globals.raw_set(&mut rt, queue_name, queue.clone())?;
        run(&mut rt, prelude, "api:")?;

        let state = rt.create_table()?;
        for (key, value) in memory {
            match value {
                Scalar::Int(n) => state.raw_set(&mut rt, key.as_str(), *n)?,
                Scalar::Bool(b) => state.raw_set(&mut rt, key.as_str(), *b)?,
                Scalar::Text(s) => state.raw_set(&mut rt, key.as_str(), s.as_str())?,
            }
        }
        globals.raw_set(&mut rt, "memory", state.clone())?;
        Ok(Self { rt, queue, state })
    }

    pub fn execute(&mut self, chunk: &CompiledChunk, label: &str) -> Result<(), VmFault> {
        run(&mut self.rt, chunk, label)?;
        // Raw, non-recursive reads. No guest code runs after this point.
        let saved: Table = self
            .rt
            .globals()
            .raw_get(&mut self.rt, "memory")
            .map_err(|_| VmFault::State)?;
        if saved.id() != self.state.id() {
            return Err(VmFault::State);
        }
        Ok(())
    }

    pub fn memory(&mut self) -> Result<Memory, VmFault> {
        read_memory(&mut self.rt, &self.state)
    }
}

fn run(rt: &mut Runtime, chunk: &CompiledChunk, label: &str) -> Result<(), VmFault> {
    rt.load_main(chunk)?;
    match rt.run(FUEL, &mut Journal::new()) {
        Ok(StepOutcome::Completed) => Ok(()),
        Ok(
            StepOutcome::Paused(_) | StepOutcome::Terminated(TerminationReason::FuelLimitExceeded),
        ) => Err(VmFault::Fuel),
        Ok(StepOutcome::Terminated(_)) => Err(VmFault::Memory),
        _ => {
            // No guest-supplied values, strings or paths enter the diagnostic.
            let line = rt
                .lua_traceback()
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| s.split_once(label))
                .and_then(|(_, s)| s.split(':').next()?.parse().ok());
            Err(VmFault::Runtime(line))
        }
    }
}

fn read_memory(rt: &mut Runtime, state: &Table) -> Result<Memory, VmFault> {
    let mut memory = Memory::new();
    let mut prev = None;
    while let Some((key, value)) = state.next(rt, prev.as_ref())? {
        if memory.len() >= FIELDS {
            return Err(VmFault::State);
        }
        let text = |v: &Value| {
            let Value::String(s) = v else {
                return Err(VmFault::State);
            };
            let s = s.to_str(rt).map_err(|_| VmFault::State)?;
            if s.len() > TEXT {
                return Err(VmFault::State);
            }
            Ok(s.to_owned())
        };
        let v = match value {
            Value::Integer(n) => Scalar::Int(n),
            Value::Boolean(b) => Scalar::Bool(b),
            Value::String(_) => Scalar::Text(text(&value)?),
            _ => return Err(VmFault::State),
        };
        memory.insert(text(&key)?, v);
        prev = Some(key);
    }
    Ok(memory)
}
