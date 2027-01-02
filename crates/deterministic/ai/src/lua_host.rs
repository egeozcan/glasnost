//! A fresh, bounded Lua invocation for either gameplay or a player strategy.
//! Each host installs its own capability tables and decodes its private queue.

use glasnost_lua::{LinkPlan, SourceMap};
use moonseed::{
    CompiledChunk, Config, Journal, MemoryErrorPolicy, Runtime, StepOutcome, Table,
    TerminationReason, Value,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::{Arc, LazyLock};

/// Keep the original host hash layout for standalone scripts. Linked scripts
/// get a separate domain and bind the full graph in the source-text slot.
pub(crate) enum Source<'a> {
    Plain(&'a str),
    Linked(&'a LinkPlan),
}

/// Distinguish an ordinary source line from a fault in generated loader code.
#[derive(Clone, Debug)]
pub(crate) struct Locations(Option<SourceMap>);

impl Locations {
    pub fn location(&self, line: u32) -> Option<String> {
        self.0.as_ref().map(|lines| {
            lines
                .location(line)
                .unwrap_or_else(|| "module loader".into())
        })
    }
}

impl Source<'_> {
    pub fn hasher(&self) -> Sha256 {
        let mut hash = Sha256::new();
        if matches!(self, Self::Linked(_)) {
            hash.update(b"glasnost-linked\0");
        }
        hash
    }

    pub fn compile(
        self,
        label: &[u8],
        hash: &mut Sha256,
    ) -> Result<(Arc<CompiledChunk>, Locations), String> {
        match self {
            Self::Plain(source) => {
                let chunk = glasnost_lua::compile(source, label)?;
                hash.update(source);
                Ok((Arc::new(chunk), Locations(None)))
            }
            Self::Linked(plan) => {
                let linked = plan.compile(label)?;
                hash.update(linked.digest);
                Ok((linked.chunk, Locations(Some(linked.lines))))
            }
        }
    }
}

pub(crate) const FUEL: u64 = 200_000; // nocite: design: shared Lua host, work per invocation
const FIELDS: usize = 64; // nocite: design: shared Lua host, persistent state bound
const TEXT: usize = 128; // nocite: design: shared Lua host, byte limit per key or value
/// Maximum developer log entries captured per Lua invocation.
pub(crate) const MAX_LOGS: usize = 32; // nocite: design: shared Lua host, per-invocation log cap
/// Maximum printable ASCII bytes retained per developer log entry.
pub(crate) const MAX_LOG_BYTES: usize = 160; // nocite: design: shared Lua host, per-entry log byte cap
/// Maximum retained developer log entries buffered before draining.
pub(crate) const RETAINED_LOG_LIMIT: usize = 256; // nocite: design: shared Lua host, undrained buffer cap

// nocite: design: shared Lua host, dev log helper installed separately from api.lua so Program::digest stays unchanged
const LOG_API: &str = r#"
local q = _logs
_logs = nil
game.log = function(v)
    if #q < 32 then
        if v == nil then
            q[#q + 1] = "nil"
        else
            q[#q + 1] = v
        end
    end
end
"#;

// nocite: design: shared Lua host, cached immutable dev log helper bytecode
pub(crate) static LOG_PRELUDE: LazyLock<CompiledChunk> =
    LazyLock::new(|| glasnost_lua::compile(LOG_API, b"=log").expect("checked log API"));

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
    logs: Option<Table>,
}

impl Invocation {
    pub fn new(
        prelude: &CompiledChunk,
        queue_name: &str,
        memory: &Memory,
    ) -> Result<Self, VmFault> {
        // nocite: design: Lua host, independent VM quotas per invocation, no libraries or host callbacks
        // Leave cumulative `config.fuel_limit` unset so each `run()` call enforces
        // the full `FUEL` budget for its chunk without preludes stealing user fuel.
        let mut config = Config::default();
        config.fuel_limit = None;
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
        Ok(Self {
            rt,
            queue,
            state,
            logs: None,
        })
    }

    /// Install `game.log(v)` backed by a private queue after `game` has been
    /// placed in globals. Kept outside `api.lua` so `Program::digest()` and
    /// simulation hashes remain unaffected.
    pub fn install_game_log(&mut self) -> Result<(), VmFault> {
        let logs = self.rt.create_table()?;
        self.rt
            .globals()
            .raw_set(&mut self.rt, "_logs", logs.clone())?;
        run(&mut self.rt, &LOG_PRELUDE, "log:")?;
        self.logs = Some(logs);
        Ok(())
    }

    /// Read bounded, sanitized developer log lines captured during execution.
    pub fn take_logs(&mut self) -> Vec<String> {
        let Some(logs) = self.logs.take() else {
            return Vec::new();
        };
        read_logs(&mut self.rt, &logs)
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

pub(crate) fn read_logs(rt: &mut Runtime, logs: &Table) -> Vec<String> {
    let mut out = Vec::new();
    for i in 1..=MAX_LOGS {
        let Ok(value) = logs.raw_get::<_, Value>(rt, i as i64) else {
            break;
        };
        if matches!(value, Value::Nil) {
            break;
        }
        let line = match value {
            Value::String(s) => match s.to_str(rt) {
                Ok(text) => sanitize_log(text),
                Err(_) => "<non-utf8>".to_owned(),
            },
            Value::Integer(n) => n.to_string(),
            Value::Boolean(b) => if b { "true" } else { "false" }.to_owned(),
            Value::Table(_) => "<table>".to_owned(),
            _ => "<value>".to_owned(),
        };
        out.push(line);
    }
    out
}

fn sanitize_log(text: &str) -> String {
    text.bytes()
        .filter(|b| b.is_ascii_graphic() || *b == b' ')
        .take(MAX_LOG_BYTES)
        .map(char::from)
        .collect()
}

#[cfg(test)]
pub(crate) fn test_plan(entry: &str, module: &str) -> LinkPlan {
    use glasnost_lua::{Module, Unit};

    LinkPlan::new(
        &Unit::parse(entry).unwrap(),
        &[Module {
            name: "base:helper",
            unit: &Unit::parse(module).unwrap(),
            bindings: &BTreeMap::new(),
        }],
        &BTreeMap::from([("lib".into(), 0)]),
    )
    .unwrap()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preludes_and_game_log_do_not_steal_user_fuel_budget() {
        let prelude = glasnost_lua::compile("game = {}", b"=api").unwrap();
        let run_loop = |n: u64, with_log: bool| {
            let mut inv = Invocation::new(&prelude, "_q", &Memory::new()).unwrap();
            if with_log {
                inv.install_game_log().unwrap();
            }
            let src = format!("local i = {n}; while i > 0 do i = i - 1 end");
            let chunk = glasnost_lua::compile(&src, b"=user").unwrap();
            inv.execute(&chunk, "user:")
        };

        // Find the largest loop count that fits within the exact FUEL budget without game.log.
        let mut lo = 1u64;
        let mut hi = FUEL;
        while lo < hi {
            let mid = lo + (hi - lo).div_ceil(2);
            if run_loop(mid, false).is_ok() {
                lo = mid;
            } else {
                hi = mid - 1;
            }
        }
        assert!(lo > 1);
        assert_eq!(run_loop(lo, false), Ok(()));
        assert_eq!(run_loop(lo + 1, false), Err(VmFault::Fuel));
        // Installing LOG_PRELUDE must not steal a single instruction from the user script.
        assert_eq!(run_loop(lo, true), Ok(()));
        assert_eq!(run_loop(lo + 1, true), Err(VmFault::Fuel));
    }
}
