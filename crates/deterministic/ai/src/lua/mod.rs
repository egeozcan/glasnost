//! Player-view Lua skirmish strategies. See docs/dev/lua-ai.md.

mod observation;
mod orders;
mod preview;
mod program;
mod vm;

use std::sync::Arc;

use glasnost_map::Map;
use glasnost_sim::orders::Order;
use glasnost_sim::probe::Probe;
use glasnost_sim::world::{AiDifficulty, HouseId, ObjectId};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::scripts::{AiScript, Schedule, View};

pub use crate::scripts::{MAX_MOD_AIS, MOD_ID_BASE};
pub use program::{Program, SOURCE_LIMIT};
pub use vm::Fault;

/// Stable skirmish script ID for the Lua seat.
pub const ID: u8 = 5; // nocite: design: own AI, fifth script
/// Version of the Lua API, included in the program's identity.
pub const VERSION: i32 = 1; // nocite: design: own AI, scripting interface

/// One skirmish seat. Only deterministic data is saved, never a VM or code.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Lua {
    house: HouseId,
    map: preview::Summary,
    memory: crate::lua_host::Memory,
    fault: Option<Fault>,
    digest: [u8; 32], // nocite: SHA-256
    #[serde(skip, default = "Program::bundled")]
    program: Program,
    #[serde(skip, default)]
    logs: Vec<String>,
}

impl Lua {
    pub(crate) fn start(map: &Map, house: HouseId) -> Self {
        let program = Program::bundled();
        Self {
            house,
            map: preview::Summary::new(map),
            memory: crate::lua_host::Memory::new(),
            fault: None,
            digest: *program.digest(),
            program,
            logs: Vec::new(),
        }
    }

    /// Why this seat stopped, if a decision failed.
    pub fn fault(&self) -> Option<Fault> {
        self.fault
    }

    /// Drain developer log lines emitted by this seat via `game.log(...)`.
    pub(crate) fn take_logs(&mut self) -> Vec<String> {
        std::mem::take(&mut self.logs)
    }

    pub(crate) fn program(&self) -> &Program {
        &self.program
    }

    pub(crate) fn set_program(&mut self, program: &Program) {
        self.digest = *program.digest();
        self.program = program.clone();
    }

    pub(crate) fn restore(
        &mut self,
        program: Option<&Program>,
        world: &glasnost_sim::world::World,
    ) -> Result<(), Fault> {
        if !crate::lua_host::valid_memory(&self.memory) {
            return Err(Fault::State);
        }
        if !self.map.valid(world.cells.footprint(), world.theater) {
            return Err(Fault::Program);
        }
        if let Some(program) = program {
            self.program = program.clone();
        }
        if self.program.digest() != &self.digest {
            return Err(Fault::Program);
        }
        Ok(())
    }

    // The map name alone needn't identify the preview (e.g. tournament
    // listings). Include everything that can change the initial Lua input.
    // nocite: SHA-256
    pub(crate) fn replay_id(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(self.digest);
        h.update(postcard::to_allocvec(&self.map).expect("map summary serializes"));
        h.finalize().into()
    }
}

impl AiScript for Lua {
    fn house(&self) -> HouseId {
        self.house
    }

    fn think<P: Probe>(
        &mut self,
        view: &View<'_>,
        schedule: Schedule,
        level: AiDifficulty,
        _: Option<Arc<[ObjectId]>>,
        _: &mut P,
    ) -> Vec<Order> {
        if !schedule.thinks || self.fault.is_some() || view.house() != self.house {
            return Vec::new();
        }
        if self.program.digest() != &self.digest {
            self.fault = Some(Fault::Program);
            return Vec::new();
        }
        let (snapshot, handles) = observation::observe(view, level);
        match vm::decide_with_logs(&self.program, &self.map, &snapshot, &self.memory) {
            Ok((intents, memory, logs)) => {
                self.memory = memory;
                let room = crate::lua_host::RETAINED_LOG_LIMIT.saturating_sub(self.logs.len());
                self.logs.extend(logs.into_iter().take(room));
                orders::translate(view.world(), self.house, &handles, &snapshot.ore, &intents)
            }
            Err(fault) => {
                self.fault = Some(fault);
                Vec::new()
            }
        }
    }
}

#[cfg(test)]
mod tests;
