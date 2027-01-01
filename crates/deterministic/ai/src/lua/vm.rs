//! One isolated Lua invocation. This module has no World or simulation
//! object IDs. It consumes plain values and returns player gestures.

use std::collections::BTreeMap;
use std::fmt;

use glasnost_map::{CellXY, Theater};
use glasnost_sim::targeting::KeyCommand;
use moonseed::{Runtime, Table, Value};
use serde::{Deserialize, Serialize};

use crate::lua_host::{Invocation, Memory, VmFault};

use super::observation::{Label, Piece, Snapshot};
use super::preview::Summary;
use super::program::{PRELUDE, Program};

pub(super) const REQUESTS: usize = 64; // nocite: design: own AI, host work per decision

/// A failed decision. Its output is discarded and this seat stops thinking.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    /// Instruction budget spent.
    Fuel,
    /// The VM hit a memory or allocation limit.
    Memory,
    /// Invalid or oversized persistent state.
    State,
    /// Invalid arguments or a handle that wasn't issued for this purpose.
    Request,
    /// Too many gestures in one decision.
    TooMany,
    /// Uncaught Lua error, with source line when available.
    Runtime(Option<u32>),
    /// The saved program is unavailable.
    Program,
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Fuel => "instruction limit exceeded",
            Self::Memory => "VM memory limit exceeded",
            Self::State => "invalid memory (use up to 64 short string keys and scalar values)",
            Self::Request => "invalid order arguments (use current handles and integer cells)",
            Self::TooMany => "more than 64 orders in one decision",
            Self::Runtime(None) => "Lua runtime error",
            Self::Runtime(Some(line)) => return write!(f, "Lua runtime error at line {line}"),
            Self::Program => "Lua strategy mismatch",
        })
    }
}

// Only allocation/VM operations get this default. Decode failures below
// explicitly distinguish invalid order arguments and persistent state.
impl From<moonseed::Error> for Fault {
    fn from(_: moonseed::Error) -> Self {
        Self::Memory
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Intent {
    Key(usize, KeyCommand),
    Move(usize, CellXY, bool),
    Attack(usize, usize),
    Harvest(usize, usize),
    Build(usize),
    Hold(usize),
    Cancel(usize),
    Place(usize, CellXY),
    PlaceNear(usize, usize),
}

#[cfg(test)]
pub(super) fn decide(
    program: &Program,
    map: &Summary,
    snapshot: &Snapshot,
    memory: &Memory,
) -> Result<(Vec<Intent>, Memory), Fault> {
    decide_with_logs(program, map, snapshot, memory).map(|(intents, memory, _)| (intents, memory))
}

pub(super) fn decide_with_logs(
    program: &Program,
    map: &Summary,
    snapshot: &Snapshot,
    memory: &Memory,
) -> Result<(Vec<Intent>, Memory, Vec<String>), Fault> {
    let mut vm = Invocation::new(&PRELUDE, "_orders", memory)?;
    let handles = install(&mut vm.rt, map, snapshot)?;
    vm.install_game_log()?;
    vm.execute(&program.chunk, "strategy:")?;
    let intents = read_queue(&mut vm.rt, &vm.queue, &handles)?;
    let memory = vm.memory()?;
    let logs = vm.take_logs();
    Ok((intents, memory, logs))
}

impl From<VmFault> for Fault {
    fn from(error: VmFault) -> Self {
        match error {
            VmFault::Fuel => Self::Fuel,
            VmFault::Memory => Self::Memory,
            VmFault::State => Self::State,
            VmFault::Runtime(line) => Self::Runtime(line),
        }
    }
}

// Moonseed table identities are never reused. Even changing all the fields
// of a table, deleting it from a list or forging a lookalike can't change
// the private mapping. Indices below refer only to this snapshot.
type Index = BTreeMap<moonseed::ObjectId, usize>;

#[derive(Default)]
struct Indices {
    own: Index,
    contacts: Index,
    icons: Index,
    ore: Index,
}

fn point(rt: &mut Runtime, at: CellXY) -> moonseed::Result<Table> {
    let t = rt.create_table()?;
    t.raw_set(rt, "x", at.x)?;
    t.raw_set(rt, "y", at.y)?;
    Ok(t)
}

fn label(rt: &mut Runtime, t: &Table, l: &Label) -> moonseed::Result<()> {
    t.raw_set(rt, "kind", l.kind)?;
    t.raw_set(rt, "role", l.role)?;
    t.raw_set(rt, "name", l.name.as_str())
}

fn pieces(rt: &mut Runtime, list: &[Piece], index: &mut Index) -> moonseed::Result<Table> {
    let result = rt.create_table()?;
    for (i, p) in list.iter().enumerate() {
        let t = point(rt, p.at)?;
        label(rt, &t, &p.label)?;
        t.raw_set(rt, "relation", p.relation)?;
        if let Some((hp, resting)) = p.status {
            t.raw_set(rt, "health", hp)?;
            t.raw_set(rt, "resting", resting)?;
        }
        index.insert(t.id(), i);
        result.raw_set(rt, i + 1, t)?;
    }
    Ok(result)
}

fn install(rt: &mut Runtime, m: &Summary, s: &Snapshot) -> moonseed::Result<Indices> {
    let mut ids = Indices::default();
    let game = rt.create_table()?;
    game.raw_set(rt, "version", super::VERSION)?;
    game.raw_set(rt, "tick", s.tick)?;
    game.raw_set(rt, "difficulty", s.level.name().to_ascii_lowercase())?;
    game.raw_set(rt, "credits", s.credits)?;
    game.raw_set(rt, "power", s.output)?;
    game.raw_set(rt, "drain", s.drain)?;
    game.raw_set(rt, "starting_credits", s.starting_credits)?;
    game.raw_set(rt, "bases", s.bases)?;
    game.raw_set(rt, "crates", s.crates)?;
    game.raw_set(rt, "build_off_ally", s.build_off_ally)?;
    game.raw_set(rt, "redeploy", s.redeploy)?;
    game.raw_set(rt, "short_game", s.short_game)?;
    game.raw_set(rt, "superweapons", s.superweapons)?;
    let map = rt.create_table()?;
    map.raw_set(rt, "width", m.width)?;
    map.raw_set(rt, "height", m.height)?;
    map.raw_set(
        rt,
        "theater",
        match m.theater {
            Theater::Temperate => "temperate",
            Theater::Snow => "snow",
            Theater::Urban => "urban",
            Theater::Desert => "desert",
            Theater::NewUrban => "newurban",
            Theater::Lunar => "lunar",
        },
    )?;
    if let Some(water) = m.water {
        map.raw_set(rt, "water_percent", water)?;
    }
    let starts = rt.create_table()?;
    for (i, &(number, at)) in m.starts.iter().enumerate() {
        let t = point(rt, at)?;
        t.raw_set(rt, "number", number)?;
        starts.raw_set(rt, i + 1, t)?;
    }
    map.raw_set(rt, "starts", starts)?;
    game.raw_set(rt, "map", map)?;
    let own = pieces(rt, &s.own, &mut ids.own)?;
    let contacts = pieces(rt, &s.contacts, &mut ids.contacts)?;
    game.raw_set(rt, "own", own)?;
    game.raw_set(rt, "contacts", contacts)?;
    let icons = rt.create_table()?;
    for (i, icon) in s.icons.iter().enumerate() {
        let t = rt.create_table()?;
        label(rt, &t, &icon.label)?;
        t.raw_set(rt, "price", icon.price)?;
        t.raw_set(rt, "queued", icon.queued)?;
        t.raw_set(rt, "available", icon.available)?;
        t.raw_set(rt, "ready", icon.state.is_some_and(|s| s.ready))?;
        t.raw_set(rt, "on_hold", icon.state.is_some_and(|s| s.on_hold))?;
        t.raw_set(rt, "stage", icon.state.map_or(0, |s| s.stage))?;
        ids.icons.insert(t.id(), i);
        icons.raw_set(rt, i + 1, t)?;
    }
    game.raw_set(rt, "icons", icons)?;
    let ore = rt.create_table()?;
    for (i, &at) in s.ore.iter().enumerate() {
        let t = point(rt, at)?;
        ids.ore.insert(t.id(), i);
        ore.raw_set(rt, i + 1, t)?;
    }
    game.raw_set(rt, "ore", ore)?;
    rt.globals().raw_set(rt, "game", game)?;
    Ok(ids)
}

fn read_queue(rt: &mut Runtime, queue: &Table, ids: &Indices) -> Result<Vec<Intent>, Fault> {
    let mut intents = Vec::new();
    let mut prev = None;
    while let Some((key, value)) = queue.next(rt, prev.as_ref())? {
        if intents.len() == REQUESTS {
            return Err(Fault::TooMany);
        }
        if !matches!(key, Value::Integer(i) if i == intents.len() as i64 + 1) {
            return Err(Fault::Request);
        }
        let Value::Table(t) = value else {
            return Err(Fault::Request);
        };
        intents.push(decode(rt, &t, ids)?);
        prev = Some(key);
    }
    Ok(intents)
}

// nocite: design: own AI, the four positional fields emitted by api.lua
fn decode(rt: &mut Runtime, t: &Table, ids: &Indices) -> Result<Intent, Fault> {
    let tag: moonseed::LuaString = t.raw_get(rt, 1).map_err(|_| Fault::Request)?;
    let a: Table = t.raw_get(rt, 2).map_err(|_| Fault::Request)?;
    let b: Value = t.raw_get(rt, 3)?;
    let c: Value = t.raw_get(rt, 4)?;
    let get = |list: &Index, table: &Table| list.get(&table.id()).copied().ok_or(Fault::Request);
    let other = |list: &Index| match &b {
        Value::Table(t) => get(list, t),
        _ => Err(Fault::Request),
    };
    let cell = || match (&b, &c) {
        (Value::Integer(x), Value::Integer(y)) => Ok(CellXY::new(
            i32::try_from(*x).map_err(|_| Fault::Request)?,
            i32::try_from(*y).map_err(|_| Fault::Request)?,
        )),
        _ => Err(Fault::Request),
    };
    let actor = || get(&ids.own, &a);
    let icon = || get(&ids.icons, &a);
    Ok(match tag.to_str(rt).map_err(|_| Fault::Request)? {
        "deploy" => Intent::Key(actor()?, KeyCommand::Deploy),
        "stop" => Intent::Key(actor()?, KeyCommand::Stop),
        "guard" => Intent::Key(actor()?, KeyCommand::Guard),
        "scatter" => Intent::Key(actor()?, KeyCommand::Scatter),
        "move" => Intent::Move(actor()?, cell()?, false),
        "attack_move" => Intent::Move(actor()?, cell()?, true),
        "attack" => Intent::Attack(actor()?, other(&ids.contacts)?),
        "harvest" => Intent::Harvest(actor()?, other(&ids.ore)?),
        "build" => Intent::Build(icon()?),
        "hold" => Intent::Hold(icon()?),
        "cancel" => Intent::Cancel(icon()?),
        "place" => Intent::Place(icon()?, cell()?),
        "place_near" => Intent::PlaceNear(icon()?, other(&ids.own)?),
        _ => return Err(Fault::Request),
    })
}
