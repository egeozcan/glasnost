//! Copy bounded observations in. Read a private command queue and scalar
//! memory out. Guest table fields never establish identity or authority.

use std::{collections::BTreeMap, fmt};

use glasnost_sim::combat::damage;
use glasnost_sim::combat::veterancy::{Rank, rank_of};
use glasnost_sim::econ::TypeRef;
use glasnost_sim::gameplay::{
    Change, EVENT_LIMIT, Event, EventKind, Events, live_unit, percent, speed_supported,
};
use glasnost_sim::rules::Kind;
use glasnost_sim::world::{HouseId, ObjectId, Pos, World};
use moonseed::{Runtime, Table, Value};
use serde::{Deserialize, Serialize};

use super::{PRELUDE, Program, VERSION, VmFault};
use crate::lua_host::{Invocation, Memory};

const ROSTER_LIMIT: usize = 256; // nocite: design: gameplay observation budget
const SCAN_LIMIT: usize = 8192; // nocite: design: bound work on maps full of terrain objects
const NAME_BYTES: usize = 96; // nocite: design: same UTF-8 limit as the player view
const COMMAND_LIMIT: usize = 128; // nocite: design: per-call gameplay budget
const MESSAGE_BYTES: usize = 96; // nocite: design: one short status message

/// A script that failed validation or execution is stopped for the match.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    /// Execution failed or the script tried to persist invalid state.
    Vm(VmFault),
    /// A target was not a live unit handle in this snapshot.
    Target,
    /// Missing, noninteger, out-of-bounds or unsupported unit change.
    Value,
    /// Too many commands in one invocation.
    TooMany,
    /// More than one notice, or text outside the supported character/size limits.
    Message,
}

impl From<VmFault> for Fault {
    fn from(value: VmFault) -> Self {
        Self::Vm(value)
    }
}

impl From<moonseed::Error> for Fault {
    fn from(value: moonseed::Error) -> Self {
        Self::Vm(value.into())
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Vm(e) => e.fmt(f),
            Self::Target => f.write_str("expected a current live unit handle"),
            Self::Value => f.write_str("invalid unit change (check integer, range and unit kind)"),
            Self::TooMany => write!(f, "more than {COMMAND_LIMIT} commands in a batch"),
            Self::Message => write!(
                f,
                "use one notice of 1-{MESSAGE_BYTES} printable ASCII characters"
            ),
        }
    }
}

pub(super) struct Batch<'a> {
    pub tick: i32,
    pub start: bool,
    pub timed: bool,
    pub facts: Option<&'a Events>,
    pub count: u32,
}

pub(super) struct Output {
    pub memory: Memory,
    pub changes: Vec<(ObjectId, Change)>,
    pub notice: Option<String>,
    pub logs: Vec<String>,
}

#[derive(Default)]
struct Handles {
    // All copies of a unit in the same batch share one table. Resolve a
    // request by the table's VM identity, even if Lua changed every field.
    tables: BTreeMap<ObjectId, Table>,
    ids: BTreeMap<moonseed::ObjectId, ObjectId>,
    keys: BTreeMap<&'static str, moonseed::LuaString>,
}

impl Handles {
    // Converting an &str to a Lua value allocates in the VM. Reuse each
    // fixed field name across the whole batch, including the roster.
    fn set(
        &mut self,
        rt: &mut Runtime,
        t: &Table,
        field: &'static str,
        value: impl moonseed::IntoLua,
    ) -> moonseed::Result<()> {
        use std::collections::btree_map::Entry;
        let key = match self.keys.entry(field) {
            Entry::Occupied(e) => e.into_mut(),
            Entry::Vacant(e) => e.insert(rt.create_string(field)?),
        };
        t.raw_set(rt, &*key, value)
    }

    fn describe(
        &mut self,
        rt: &mut Runtime,
        w: &World,
        id: ObjectId,
        of: TypeRef,
        owner: Option<HouseId>,
        pos: Pos,
    ) -> moonseed::Result<(Table, &'static str)> {
        let t = rt.create_table()?;
        let name = crate::scripted::name_of(w, of);
        self.set(rt, &t, "id", i64::from(id.0))?;
        self.set(
            rt,
            &t,
            "name",
            &name[..name.floor_char_boundary(NAME_BYTES)],
        )?;
        let kind = match of.kind {
            Kind::Vehicle => "vehicle",
            Kind::Infantry => "infantry",
            Kind::Aircraft => "aircraft",
            _ => "other",
        };
        if let Some(h) = owner {
            self.set(rt, &t, "owner", i32::from(h.0))?;
        }
        let at = pos.cell();
        self.set(rt, &t, "x", at.x)?;
        self.set(rt, &t, "y", at.y)?;
        Ok((t, kind))
    }

    fn unit(
        &mut self,
        rt: &mut Runtime,
        w: &World,
        id: ObjectId,
    ) -> moonseed::Result<Option<Table>> {
        if let Some(t) = self.tables.get(&id) {
            return Ok(Some(t.clone()));
        }
        let Some(o) = live_unit(w, id) else {
            return Ok(None);
        };
        let of = TypeRef {
            kind: o.kind,
            index: o.type_index,
        };
        let (t, kind) = self.describe(rt, w, id, of, o.owner, o.pos)?;
        self.set(rt, &t, "kind", kind)?;
        self.set(rt, &t, "health", o.health)?;
        self.set(rt, &t, "max_health", damage::strength(w, id))?;
        // spec: S-0311 claim 1. Expose the derived rank, never raw experience.
        let rank = match rank_of(o.combat.experience) {
            Rank::Rookie => "rookie",
            Rank::Veteran => "veteran",
            Rank::Elite => "elite",
        };
        self.set(rt, &t, "rank", rank)?;
        // spec: S-0301 claims 10 and 11. An unset countdown differs from zero.
        self.set(rt, &t, "ammo", o.combat.ammo)?;
        if let Some(left) = o.combat.reload_left {
            self.set(rt, &t, "reload_left", left)?;
        }
        // spec: S-0301 claim 1. Report the first eligible tick, so a new
        // unit starts at zero instead of exposing the internal sentinel.
        self.set(rt, &t, "rearm_until", o.combat.rearm_until.max(0))?;
        let mode = w.rules().mode;
        if speed_supported(o) {
            self.set(rt, &t, "speed", percent(o.speed_bonus, mode))?;
        }
        self.set(rt, &t, "firepower", percent(o.combat.firepower_mult, mode))?;
        self.set(rt, &t, "armour", percent(o.combat.armour_mult, mode))?;
        self.ids.insert(t.id(), id);
        self.tables.insert(id, t.clone());
        Ok(Some(t))
    }

    fn event(&mut self, rt: &mut Runtime, w: &World, event: &Event) -> moonseed::Result<Table> {
        let (t, kind) = self.describe(rt, w, event.id, event.of, event.owner, event.pos)?;
        self.set(rt, &t, "kind", event.kind.name())?;
        self.set(rt, &t, "unit_kind", kind)?;
        self.set(rt, &t, "health", event.health)?;
        if let Some(before) = event.before {
            self.set(rt, &t, "before", before)?;
        }
        if let Some(old) = event.previous_owner {
            self.set(rt, &t, "previous_owner", i32::from(old.0))?;
        }
        if event.kind != EventKind::Destroyed
            && let Some(unit) = self.unit(rt, w, event.id)?
        {
            self.set(rt, &t, "unit", unit)?;
        }
        if let Some(id) = event.attacker {
            self.set(rt, &t, "attacker_id", i64::from(id.0))?;
            if let Some(attacker) = self.unit(rt, w, id)? {
                self.set(rt, &t, "attacker", attacker)?;
            }
        }
        Ok(t)
    }
}

fn install(
    rt: &mut Runtime,
    w: &World,
    p: &Program,
    batch: Batch<'_>,
) -> moonseed::Result<Handles> {
    let game: Table = rt.globals().raw_get(rt, "game")?;
    game.raw_set(rt, "version", VERSION)?;
    game.raw_set(rt, "tick", batch.tick)?;
    let mut handles = Handles::default();
    let events = rt.create_table()?;
    let mut count: usize = 0;
    if let Some(facts) = batch.facts {
        for event in facts.matching(p.interests) {
            let item = handles.event(rt, w, event)?;
            count += 1;
            events.raw_set(rt, count, item)?;
        }
    }
    if batch.start || batch.timed {
        let item = rt.create_table()?;
        item.raw_set(rt, "kind", if batch.start { "start" } else { "timer" })?;
        events.raw_set(rt, count + 1, item)?;
    }
    game.raw_set(rt, "events", events)?;
    game.raw_set(
        rt,
        "dropped",
        i64::from(batch.count.saturating_sub(EVENT_LIMIT as u32)),
    )?;
    if p.units {
        let units = rt.create_table()?;
        let mut len: usize = 0;
        let mut truncated = w.objects.len() > SCAN_LIMIT;
        for o in w.objects.values().take(SCAN_LIMIT) {
            if len == ROSTER_LIMIT {
                if live_unit(w, o.id).is_some() {
                    truncated = true;
                    break;
                }
            } else if let Some(t) = handles.unit(rt, w, o.id)? {
                len += 1;
                units.raw_set(rt, len, t)?;
            }
        }
        game.raw_set(rt, "units", units)?;
        game.raw_set(rt, "units_truncated", truncated)?;
    }
    Ok(handles)
}

pub(super) fn run(
    w: &World,
    program: &Program,
    batch: Batch<'_>,
    memory: &Memory,
) -> Result<Output, Fault> {
    let mut vm = Invocation::new(&PRELUDE, "_changes", memory)?;
    let handles = install(&mut vm.rt, w, program, batch)?;
    vm.install_game_log()?;
    vm.execute(&program.chunk, "gameplay:")?;
    let mut out = Output {
        memory: vm.memory()?,
        changes: Vec::new(),
        notice: None,
        logs: Vec::new(),
    };
    let mut prev = None;
    let rt = &mut vm.rt;
    while let Some((key, value)) = vm.queue.next(rt, prev.as_ref())? {
        let len = out.changes.len() + usize::from(out.notice.is_some());
        if len >= COMMAND_LIMIT {
            return Err(Fault::TooMany);
        }
        if !matches!(key, Value::Integer(n) if n == len as i64 + 1) {
            return Err(Fault::Value);
        }
        let Value::Table(t) = value else {
            return Err(Fault::Value);
        };
        decode(rt, w, &handles, &t, &mut out)?;
        prev = Some(key);
    }
    out.logs = vm.take_logs();
    Ok(out)
}

// nocite: design: the three positional arguments of the trusted API prelude
fn decode(
    rt: &mut Runtime,
    w: &World,
    handles: &Handles,
    t: &Table,
    out: &mut Output,
) -> Result<(), Fault> {
    let tag: moonseed::LuaString = t.raw_get(rt, 1).map_err(|_| Fault::Value)?;
    let target: Value = t.raw_get(rt, 2)?;
    let arg: Value = t.raw_get(rt, 3)?;
    let name = tag.to_str(rt).map_err(|_| Fault::Value)?;
    if name == "notify" {
        let Value::String(s) = target else {
            return Err(Fault::Message);
        };
        let text = s.to_str(rt).map_err(|_| Fault::Message)?;
        if out.notice.is_some()
            || !(1..=MESSAGE_BYTES).contains(&text.len())
            || !text.bytes().all(|b| b.is_ascii_graphic() || b == b' ')
        {
            return Err(Fault::Message);
        }
        out.notice = Some(text.to_owned());
        return Ok(());
    }
    let Value::Table(handle) = target else {
        return Err(Fault::Target);
    };
    let id = *handles.ids.get(&handle.id()).ok_or(Fault::Target)?;
    let Value::Integer(n) = arg else {
        return Err(Fault::Value);
    };
    let n = i32::try_from(n).map_err(|_| Fault::Value)?;
    let change = match name {
        "health" => Change::Health(n),
        "repair" => Change::Repair(n),
        "speed" => Change::Speed(n),
        "armour" => Change::Armour(n),
        "firepower" => Change::Firepower(n),
        _ => return Err(Fault::Value),
    };
    if !change.valid(w, id) {
        return Err(Fault::Value);
    }
    out.changes.push((id, change));
    Ok(())
}
