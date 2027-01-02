//! Copy bounded observations in. Serve bounded on-demand queries via Moonseed
//! 0.2.0's Wait API. Read a private command queue, bounded nested memory, and
//! deterministic PRNG state out. Guest table fields never establish identity or
//! authority.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use glasnost_lua::options::{self, Scalar};
use glasnost_map::{CellXY, NO_OVERLAY};
use glasnost_sim::combat::damage;
use glasnost_sim::combat::veterancy::{Rank, rank_of};
use glasnost_sim::econ::{TypeRef, power, resource, shroud, victory};
use glasnost_sim::gameplay::{
    Action, Change, EVENT_LIMIT, Event, EventExtra, EventKind, Events, MAX_CREDITS,
    MAX_TAG_KEY_BYTES, MAX_TAG_VALUE_BYTES, MAX_TAGGED_OBJECTS, MAX_TAGS_PER_OBJECT,
    POWER_OFFSET_LIMIT, ScriptOrder, TagValue, TargetRef, live_building, live_unit, percent,
    resolve_building_type, resolve_mobile_type, resolve_superweapon, speed_supported,
    superweapon_kind_name, type_speed_supported, valid_house, valid_player_house,
};
use glasnost_sim::mod_actions::{self, ModTarget};
use glasnost_sim::mod_hud::{
    self, ColorToken, HudBatchError, HudOp, IconToken, Objective, ObjectiveStatus, RecordInput,
    RecordKindInput, Scope, StagedBatch,
};
use glasnost_sim::mod_options::{ModOptions, Value as OptionValue};
use glasnost_sim::orders::{WINDOW_MAX, WINDOW_MIN};
use glasnost_sim::rules::{Behaviour, Kind};
use glasnost_sim::superweapons::SwKind;
use glasnost_sim::world::{HouseId, HouseRole, Layer, ObjectId, Pos, World};
use moonseed::{
    CompiledChunk, Completion, Config, HostRegistry, Journal, MemoryErrorPolicy, MultiValue,
    NativePolicy, NativeReturn, Runtime, StepOutcome, Table, TerminationReason, Value, WaitRequest,
};
use serde::{Deserialize, Serialize};

use super::memory::{GameplayMemory, install_memory, read_memory};
use super::{
    API_VERSION, EXT_PRELUDE, HUD_PRELUDE, MISSION_PRELUDE, PRELUDE, Program, VERSION, VmFault,
};
use crate::lua_host::{FUEL, LOG_PRELUDE, read_logs};

const ROSTER_LIMIT: usize = 256; // nocite: design: gameplay observation budget
const SCAN_LIMIT: usize = 8192; // nocite: design: bound work on maps full of terrain objects
const NAME_BYTES: usize = 96; // nocite: design: same UTF-8 limit as the player view
const COMMAND_LIMIT: usize = 128; // nocite: design: per-call gameplay budget
const MESSAGE_BYTES: usize = 96; // nocite: design: one short status message

const MAX_QUERIES: usize = 32; // nocite: design: max on-demand queries per batch
const MAX_QUERY_ARGS: usize = 6; // nocite: design: max positional args in one query wait
const QUERY_FUEL_COST: u64 = 500; // nocite: design: fuel surcharge per host query
const MAX_SPATIAL_RADIUS: i32 = 25; // nocite: design: max radius for spatial queries (~1963 cells)
const MAX_RECT_CELLS: i64 = 2048; // nocite: design: max cell area for rect spatial queries
const MAX_SPATIAL_RESULTS: usize = 64; // nocite: design: max entities returned per query
const MAX_FILTER_KEYS: usize = 8; // nocite: design: max keys in spatial filter table
const MAX_WINNER_LIST: usize = 16; // nocite: design: max houses in declare_winner array

const MAX_SPAWNS_PER_BATCH: usize = 16; // nocite: design: per-batch spawn budget
const MAX_TRANSFORMS_PER_BATCH: usize = 16; // nocite: design: per-batch transform budget
const MAX_WEAPONS_PER_BATCH: usize = 8; // nocite: design: per-batch weapon detonation budget
const MAX_SUPERWEAPONS_PER_BATCH: usize = 4; // nocite: design: per-batch superweapon/paradrop budget
const MAX_SHROUD_OPS_PER_BATCH: usize = 16; // nocite: design: per-batch shroud/reveal budget
const MAX_TERRAIN_OPS_PER_BATCH: usize = 32; // nocite: design: per-batch ore/overlay/terrain budget
const MAX_SHROUD_RADIUS: i32 = 10; // spec: S-0409 Constants (largest sight radius: 10 cells)
const MAX_HUD_ACTION_ID_BYTES: usize = 32; // nocite: design: #634 matches #632 action ID bound
const MAX_HUD_TOKEN_BYTES: usize = 16; // nocite: design: #634 bounded HUD field and token names

const MAX_VM_OBJECTS: u32 = 32_768; // nocite: design: Lua host per-call object budget
const MAX_VM_STACK_SLOTS: u32 = 4096; // nocite: design: Lua host per-call stack budget
const MAX_VM_LOGICAL_HEAP: u64 = 8 * 1024 * 1024; // nocite: design: Lua host per-call heap budget
const MAX_VM_STRING_BYTES: u64 = 16 * 1024; // nocite: design: Lua host per-call string budget

const QUERY_SYMBOL: &str = "gameplay_query"; // nocite: design: Moonseed host query symbol

/// A script that failed validation or execution is stopped for the match.
/// Variant order `0..=4` is preserved for v1 save/hash compatibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Fault {
    /// Execution failed or the script tried to persist invalid state.
    Vm(VmFault),
    /// A target was not a live unit or building handle in this snapshot.
    Target,
    /// Missing, noninteger, out-of-bounds or unsupported command argument.
    Value,
    /// Too many commands in one invocation.
    TooMany,
    /// More than one notice, or text outside the supported character/size limits.
    Message,
    /// Per-batch or world budget exceeded (spawns, transforms, weapons, queries, tags).
    Budget,
    /// Invalid spatial or read query arguments.
    Query,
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
            Self::Vm(VmFault::State) => {
                f.write_str("invalid memory (exceeds key, depth, type, or size limits)")
            }
            Self::Vm(e) => e.fmt(f),
            Self::Target => f.write_str("expected a current live unit or building handle"),
            Self::Value => f.write_str(
                "invalid gameplay command argument (check integer, range, cell, house, type and kind)",
            ),
            Self::TooMany => write!(f, "more than {COMMAND_LIMIT} commands in a batch"),
            Self::Message => write!(
                f,
                "use one notice of 1-{MESSAGE_BYTES} printable ASCII characters"
            ),
            Self::Budget => f.write_str(
                "gameplay budget exceeded (spawns, transforms, weapons, superweapons, terrain, shroud, queries or tags)",
            ),
            Self::Query => {
                f.write_str("invalid gameplay query (check coords, radius <= 25, rect <= 2048, filter)")
            }
        }
    }
}

pub(super) struct Batch<'a> {
    pub options: &'a ModOptions,
    pub tick: i32,
    pub start: bool,
    pub timed: bool,
    pub facts: Option<&'a Events>,
    pub count: u32,
    pub publisher_index: usize,
}

// nocite: design: two 32-bit PRNG state lanes
pub(super) struct Output {
    pub memory: GameplayMemory,
    pub actions: Vec<Action>,
    pub hud: Option<StagedBatch>,
    pub notice: Option<String>,
    pub logs: Vec<String>,
    pub prng: Option<[u32; 2]>,
}

#[derive(Clone, Copy)]
struct PendingToken {
    seq: u16,
    building: bool,
    max_health: i32,
    speed_supported: bool,
}

#[derive(Default)]
struct Handles {
    v2: bool,
    hud: bool,
    mission: bool,
    options: Option<Table>,
    mission_forbidden: Vec<moonseed::ObjectId>,
    unit_tables: BTreeMap<ObjectId, Table>,
    unit_ids: BTreeMap<moonseed::ObjectId, ObjectId>,
    building_tables: BTreeMap<ObjectId, Table>,
    building_ids: BTreeMap<moonseed::ObjectId, ObjectId>,
    pending: BTreeMap<moonseed::ObjectId, PendingToken>,
    next_seq: u16,
    keys: BTreeMap<&'static str, moonseed::LuaString>,
}

impl Handles {
    fn new(v2: bool, hud: bool, mission: bool) -> Self {
        Self {
            v2,
            hud,
            mission,
            ..Self::default()
        }
    }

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

    fn set_tags(
        &mut self,
        rt: &mut Runtime,
        w: &World,
        t: &Table,
        id: ObjectId,
    ) -> moonseed::Result<()> {
        if !self.v2 {
            return Ok(());
        }
        let Some(tags) = w.gameplay_ext.as_ref().and_then(|g| g.tags.get(&id)) else {
            return Ok(());
        };
        if tags.is_empty() {
            return Ok(());
        }
        let tbl = rt.create_table()?;
        for (k, v) in tags {
            match v {
                TagValue::Int(n) => tbl.raw_set(rt, k.as_str(), *n)?,
                TagValue::Bool(b) => tbl.raw_set(rt, k.as_str(), *b)?,
                TagValue::Text(s) => tbl.raw_set(rt, k.as_str(), s.as_str())?,
            }
        }
        self.set(rt, t, "tags", tbl)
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
        let kind = kind_name(of.kind);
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
        if let Some(t) = self.unit_tables.get(&id) {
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
        // spec: S-0301 claim 1. Report the first eligible tick.
        self.set(rt, &t, "rearm_until", o.combat.rearm_until.max(0))?;
        let mode = w.rules().mode;
        if speed_supported(o) {
            self.set(rt, &t, "speed", percent(o.speed_bonus, mode))?;
        }
        self.set(rt, &t, "firepower", percent(o.combat.firepower_mult, mode))?;
        self.set(rt, &t, "armour", percent(o.combat.armour_mult, mode))?;
        self.set_tags(rt, w, &t, id)?;
        self.unit_ids.insert(t.id(), id);
        self.unit_tables.insert(id, t.clone());
        Ok(Some(t))
    }

    fn building(
        &mut self,
        rt: &mut Runtime,
        w: &World,
        id: ObjectId,
    ) -> moonseed::Result<Option<Table>> {
        if !self.v2 {
            return Ok(None);
        }
        if let Some(t) = self.building_tables.get(&id) {
            return Ok(Some(t.clone()));
        }
        let Some(o) = live_building(w, id) else {
            return Ok(None);
        };
        let of = TypeRef {
            kind: o.kind,
            index: o.type_index,
        };
        let (t, _) = self.describe(rt, w, id, of, o.owner, o.pos)?;
        self.set(rt, &t, "kind", "building")?;
        self.set(rt, &t, "width", o.foundation.0)?;
        self.set(rt, &t, "height", o.foundation.1)?;
        self.set(rt, &t, "health", o.health)?;
        self.set(rt, &t, "max_health", damage::strength(w, id))?;
        self.set(rt, &t, "power_output", power::building_output(w, id))?;
        self.set(rt, &t, "power_drain", power::building_drain(w, id))?;
        self.set(rt, &t, "operating", power::in_operation(w, id))?;
        self.set(
            rt,
            &t,
            "selling",
            o.econ.sale.is_some() || o.beh.seen() == Some(Behaviour::Selling),
        )?;
        self.set(rt, &t, "ammo", o.combat.ammo)?;
        self.set_tags(rt, w, &t, id)?;
        self.building_ids.insert(t.id(), id);
        self.building_tables.insert(id, t.clone());
        Ok(Some(t))
    }

    fn house_table(
        &mut self,
        rt: &mut Runtime,
        w: &World,
        h: HouseId,
    ) -> moonseed::Result<Option<Table>> {
        let Some(house) = w.houses.get(usize::from(h.0)) else {
            return Ok(None);
        };
        let t = rt.create_table()?;
        self.set(rt, &t, "id", i32::from(h.0))?;
        self.set(
            rt,
            &t,
            "name",
            &house.name[..house.name.floor_char_boundary(NAME_BYTES)],
        )?;
        let role = match house.role {
            HouseRole::Player => "player",
            HouseRole::Neutral => "neutral",
            HouseRole::Special => "special",
        };
        self.set(rt, &t, "role", role)?;
        self.set(rt, &t, "credits", house.credits)?;
        let (po, pd) = power::totals(w, h);
        self.set(rt, &t, "power_output", po)?;
        self.set(rt, &t, "power_drain", pd)?;
        let (off_o, off_d) = w
            .gameplay_ext
            .as_ref()
            .and_then(|g| g.power_offsets.get(&h).copied())
            .unwrap_or((0, 0));
        self.set(rt, &t, "power_offset_output", off_o)?;
        self.set(rt, &t, "power_offset_drain", off_d)?;
        self.set(rt, &t, "low_power", power::low_power(w, h))?;
        self.set(rt, &t, "defeated", victory::defeated(w, h))?;
        self.set(rt, &t, "removed", house.removed)?;
        self.set(rt, &t, "human", house.econ.setup.person_played)?;
        self.set(rt, &t, "ai", house.econ.setup.ai)?;
        self.set(rt, &t, "observer", house.econ.setup.observer)?;
        let allies = rt.create_table()?;
        for (idx, &ally) in house.allies.iter().enumerate() {
            allies.raw_set(rt, idx + 1, i32::from(ally.0))?;
        }
        self.set(rt, &t, "allies", allies)?;
        if let Some(start) = house.base.start {
            self.set(rt, &t, "start_x", start.x)?;
            self.set(rt, &t, "start_y", start.y)?;
        }
        Ok(Some(t))
    }

    fn event(
        &mut self,
        rt: &mut Runtime,
        w: &World,
        event: &Event,
        recipient_index: usize,
    ) -> moonseed::Result<Table> {
        match event.kind {
            EventKind::Entered
            | EventKind::Captured
            | EventKind::Damaged
            | EventKind::Destroyed => {
                let (t, kind) = self.describe(rt, w, event.id, event.of, event.owner, event.pos)?;
                self.set(rt, &t, "kind", event.kind.name())?;
                self.set(rt, &t, "unit_kind", kind)?;
                self.set(rt, &t, "health", event.health)?;
                match event.extra {
                    EventExtra::PreviousOwner(Some(old)) => {
                        self.set(rt, &t, "previous_owner", i32::from(old.0))?;
                    }
                    EventExtra::Hit { before, attacker } => {
                        self.set(rt, &t, "before", before)?;
                        if let Some(id) = attacker {
                            self.set(rt, &t, "attacker_id", i64::from(id.0))?;
                            // Keep `attacker` strictly unit-only for v1 compatibility;
                            // `attacker_building` is exposed only in v2.
                            if let Some(attacker_u) = self.unit(rt, w, id)? {
                                self.set(rt, &t, "attacker", attacker_u)?;
                            } else if self.v2
                                && let Some(attacker_b) = self.building(rt, w, id)?
                            {
                                self.set(rt, &t, "attacker_building", attacker_b)?;
                            }
                        }
                    }
                    _ => {}
                }
                if event.kind != EventKind::Destroyed
                    && let Some(unit) = self.unit(rt, w, event.id)?
                {
                    self.set(rt, &t, "unit", unit)?;
                }
                Ok(t)
            }
            EventKind::BuildingConstructed
            | EventKind::BuildingSold
            | EventKind::BuildingCaptured
            | EventKind::BuildingDamaged
            | EventKind::BuildingDestroyed => {
                let (t, _) = self.describe(rt, w, event.id, event.of, event.owner, event.pos)?;
                self.set(rt, &t, "kind", event.kind.name())?;
                self.set(rt, &t, "health", event.health)?;
                match event.extra {
                    EventExtra::Flag(flag) => {
                        let field = if event.kind == EventKind::BuildingConstructed {
                            "by_order"
                        } else {
                            "packs"
                        };
                        self.set(rt, &t, field, flag)?;
                    }
                    EventExtra::PreviousOwner(Some(old)) => {
                        self.set(rt, &t, "previous_owner", i32::from(old.0))?;
                    }
                    EventExtra::Hit { before, attacker } => {
                        self.set(rt, &t, "before", before)?;
                        if let Some(id) = attacker {
                            self.set(rt, &t, "attacker_id", i64::from(id.0))?;
                            if let Some(attacker_u) = self.unit(rt, w, id)? {
                                self.set(rt, &t, "attacker", attacker_u)?;
                            } else if let Some(attacker_b) = self.building(rt, w, id)? {
                                self.set(rt, &t, "attacker_building", attacker_b)?;
                            }
                        }
                    }
                    _ => {}
                }
                if event.kind != EventKind::BuildingDestroyed
                    && let Some(b) = self.building(rt, w, event.id)?
                {
                    self.set(rt, &t, "building", b)?;
                }
                Ok(t)
            }
            EventKind::ProductionQueued
            | EventKind::ProductionCompleted
            | EventKind::ProductionCancelled => {
                let t = rt.create_table()?;
                self.set(rt, &t, "kind", event.kind.name())?;
                let name = crate::scripted::name_of(w, event.of);
                self.set(
                    rt,
                    &t,
                    "name",
                    &name[..name.floor_char_boundary(NAME_BYTES)],
                )?;
                self.set(rt, &t, "unit_kind", kind_name(event.of.kind))?;
                if let Some(h) = event.owner {
                    self.set(rt, &t, "owner", i32::from(h.0))?;
                }
                match event.extra {
                    EventExtra::Flag(queued) => self.set(rt, &t, "queued", queued)?,
                    EventExtra::Refund(refund) => self.set(rt, &t, "refund", refund)?,
                    _ => {}
                }
                Ok(t)
            }
            EventKind::WeaponFired => {
                let (t, kind) = self.describe(rt, w, event.id, event.of, event.owner, event.pos)?;
                self.set(rt, &t, "kind", event.kind.name())?;
                self.set(rt, &t, "unit_kind", kind)?;
                if event.of.kind == Kind::Building {
                    if let Some(b) = self.building(rt, w, event.id)? {
                        self.set(rt, &t, "building", b)?;
                    }
                } else if let Some(u) = self.unit(rt, w, event.id)? {
                    self.set(rt, &t, "unit", u)?;
                }
                if let EventExtra::Weapon {
                    weapon,
                    target_cell,
                    target_obj,
                } = event.extra
                {
                    let wname = &w.rules().combat.weapon(weapon).name;
                    self.set(
                        rt,
                        &t,
                        "weapon",
                        &wname[..wname.floor_char_boundary(NAME_BYTES)],
                    )?;
                    self.set(rt, &t, "target_x", target_cell.x)?;
                    self.set(rt, &t, "target_y", target_cell.y)?;
                    if let Some(tid) = target_obj {
                        self.set(rt, &t, "target_id", i64::from(tid.0))?;
                        if let Some(tu) = self.unit(rt, w, tid)? {
                            self.set(rt, &t, "target", tu)?;
                        } else if let Some(tb) = self.building(rt, w, tid)? {
                            self.set(rt, &t, "target_building", tb)?;
                        }
                    }
                }
                Ok(t)
            }
            EventKind::SuperweaponLaunched => {
                let t = rt.create_table()?;
                self.set(rt, &t, "kind", event.kind.name())?;
                if let Some(h) = event.owner {
                    self.set(rt, &t, "owner", i32::from(h.0))?;
                }
                let at = event.pos.cell();
                self.set(rt, &t, "x", at.x)?;
                self.set(rt, &t, "y", at.y)?;
                if let EventExtra::Superweapon { sw } = event.extra
                    && let Some(ty) = w.rules().superweapons.types.get(sw as usize)
                {
                    self.set(
                        rt,
                        &t,
                        "superweapon",
                        &ty.name[..ty.name.floor_char_boundary(NAME_BYTES)],
                    )?;
                    self.set(rt, &t, "superweapon_kind", superweapon_kind_name(ty.kind))?;
                }
                Ok(t)
            }
            EventKind::HouseDefeated => {
                let t = rt.create_table()?;
                self.set(rt, &t, "kind", event.kind.name())?;
                if let Some(h) = event.owner {
                    self.set(rt, &t, "house", i32::from(h.0))?;
                }
                Ok(t)
            }
            EventKind::ModAction => {
                let t = rt.create_table()?;
                self.set(rt, &t, "kind", event.kind.name())?;
                if let Some(h) = event.owner {
                    self.set(rt, &t, "house", i32::from(h.0))?;
                }
                if let EventExtra::ModAction {
                    action_id,
                    source,
                    target,
                    target_cell,
                    choice,
                } = event.extra
                {
                    if let Some(def) = mod_actions::definitions(w)
                        .and_then(|defs| defs.actions.get(usize::from(action_id)))
                    {
                        self.set(rt, &t, "action_id", def.id.as_str())?;
                    }
                    let (kind, target_id) = match target {
                        ModTarget::None | ModTarget::Choice { .. } => ("none", None),
                        ModTarget::SelfActor => ("self", source),
                        ModTarget::Cell(_) => ("cell", None),
                        ModTarget::Unit(id) => ("unit", Some(id)),
                    };
                    self.set(rt, &t, "target_kind", kind)?;
                    if let Some(cell) = target_cell {
                        self.set(rt, &t, "x", cell.x)?;
                        self.set(rt, &t, "y", cell.y)?;
                    }
                    if let Some(choice) = choice {
                        self.set(rt, &t, "choice_key", choice.key_str())?;
                        // nocite: design: #634 one-based global script position in combined manifest order
                        self.set(rt, &t, "choice_publisher", i64::from(choice.publisher) + 1)?;
                        self.set(
                            rt,
                            &t,
                            "choice_is_mine",
                            recipient_index == usize::from(choice.publisher),
                        )?;
                    }
                    // IDs are snapshots. Only the current batch's checked
                    // handle tables can authorize writes, even for self.
                    for (id, id_key, unit_key, building_key) in [
                        (source, "source_id", "source", "source_building"),
                        (target_id, "target_id", "target", "target_building"),
                    ] {
                        if let Some(id) = id {
                            self.set(rt, &t, id_key, i64::from(id.0))?;
                            if let Some(u) = self.unit(rt, w, id)? {
                                self.set(rt, &t, unit_key, u)?;
                            } else if let Some(b) = self.building(rt, w, id)? {
                                self.set(rt, &t, building_key, b)?;
                            }
                        }
                    }
                }
                Ok(t)
            }
            EventKind::Victory => {
                let t = rt.create_table()?;
                self.set(rt, &t, "kind", event.kind.name())?;
                if let EventExtra::Victory {
                    winners,
                    losers,
                    draw,
                } = event.extra
                {
                    let wt = rt.create_table()?;
                    let mut wi: usize = 0;
                    let lt = rt.create_table()?;
                    let mut li: usize = 0;
                    for i in 0..w.houses.len() {
                        // nocite: design: bit index within 64-bit word
                        let word = i / 64;
                        let bit = i % 64; // nocite: design: bit offset in 64-bit word
                        if word >= winners.len() {
                            break;
                        }
                        if (winners[word] & (1u64 << bit)) != 0 {
                            wi += 1;
                            wt.raw_set(rt, wi, i as i32)?;
                        }
                        if (losers[word] & (1u64 << bit)) != 0 {
                            li += 1;
                            lt.raw_set(rt, li, i as i32)?;
                        }
                    }
                    self.set(rt, &t, "winners", wt)?;
                    self.set(rt, &t, "losers", lt)?;
                    self.set(rt, &t, "draw", draw)?;
                }
                Ok(t)
            }
        }
    }

    fn resolve_unit(&self, handle: &Table) -> Option<(TargetRef, Option<PendingToken>)> {
        let oid = handle.id();
        if let Some(&id) = self.unit_ids.get(&oid) {
            return Some((TargetRef::Live(id), None));
        }
        if let Some(&tok) = self.pending.get(&oid)
            && !tok.building
        {
            return Some((TargetRef::Pending(tok.seq), Some(tok)));
        }
        None
    }

    fn resolve_building(&self, handle: &Table) -> Option<(TargetRef, Option<PendingToken>)> {
        let oid = handle.id();
        if let Some(&id) = self.building_ids.get(&oid) {
            return Some((TargetRef::Live(id), None));
        }
        if let Some(&tok) = self.pending.get(&oid)
            && tok.building
        {
            return Some((TargetRef::Pending(tok.seq), Some(tok)));
        }
        None
    }

    fn resolve_any(&self, handle: &Table) -> Option<TargetRef> {
        let oid = handle.id();
        if let Some(&id) = self.unit_ids.get(&oid) {
            return Some(TargetRef::Live(id));
        }
        if let Some(&id) = self.building_ids.get(&oid) {
            return Some(TargetRef::Live(id));
        }
        self.pending
            .get(&oid)
            .map(|tok| TargetRef::Pending(tok.seq))
    }

    fn register_pending(
        &mut self,
        handle: &Table,
        building: bool,
        max_health: i32,
        speed_supported: bool,
    ) -> Result<u16, Fault> {
        let oid = handle.id();
        if self.unit_ids.contains_key(&oid)
            || self.building_ids.contains_key(&oid)
            || self.pending.contains_key(&oid)
        {
            return Err(Fault::Value);
        }
        let seq = self.next_seq;
        self.next_seq = self.next_seq.checked_add(1).ok_or(Fault::Budget)?;
        self.pending.insert(
            oid,
            PendingToken {
                seq,
                building,
                max_health,
                speed_supported,
            },
        );
        Ok(seq)
    }
}

fn kind_name(kind: Kind) -> &'static str {
    match kind {
        Kind::Vehicle => "vehicle",
        Kind::Infantry => "infantry",
        Kind::Aircraft => "aircraft",
        Kind::Building => "building",
        _ => "other",
    }
}

fn install(
    rt: &mut Runtime,
    w: &World,
    p: &Program,
    batch: Batch<'_>,
    mission_fns: Option<Table>,
) -> moonseed::Result<Handles> {
    let game: Table = rt.globals().raw_get(rt, "game")?;
    game.raw_set(rt, "version", VERSION)?;
    game.raw_set(rt, "tick", batch.tick)?;
    if p.v2 {
        game.raw_set(rt, "api_version", API_VERSION)?;
        let fp = w.cells.footprint();
        let map_tbl = rt.create_table()?;
        map_tbl.raw_set(rt, "width", fp.width)?;
        map_tbl.raw_set(rt, "height", fp.height)?;
        map_tbl.raw_set(rt, "coordinate_side", i32::from(fp.coordinate_side()))?;
        map_tbl.raw_set(rt, "playable_x", fp.local[0])?;
        map_tbl.raw_set(rt, "playable_y", fp.local[1])?;
        // nocite: design: Footprint::local array indices 2 and 3 (width and height)
        map_tbl.raw_set(rt, "playable_width", fp.local[2])?;
        // nocite: design: Footprint::local array index 3
        map_tbl.raw_set(rt, "playable_height", fp.local[3])?;
        game.raw_set(rt, "map", map_tbl)?;
    }

    let mut handles = Handles::new(p.v2, p.hud, p.mission.is_some());
    let entries = batch.options.as_slice().iter().map(|entry| {
        let value = match &entry.value {
            OptionValue::Bool(b) => Scalar::Bool(*b),
            OptionValue::Int(n) => Scalar::Int(*n),
            OptionValue::Enum(id) => Scalar::Enum(id),
        };
        (entry.key.as_str(), value)
    });
    if let (Some(meta), Some(fns)) = (p.mission_meta(), mission_fns) {
        handles.mission_forbidden.push(fns.id());
        let mission_backing = rt.create_table()?;
        mission_backing.raw_set(rt, "id", meta.key.mission_id.as_str())?;

        let houses_backing = rt.create_table()?;
        for (hid, &idx) in &meta.houses {
            houses_backing.raw_set(rt, hid.as_str(), i32::from(idx))?;
        }
        let houses_proxy = options::protect_mission_table(rt, houses_backing)?;
        handles.mission_forbidden.push(houses_proxy.id());
        mission_backing.raw_set(rt, "houses", houses_proxy)?;

        let waypoints_backing = rt.create_table()?;
        for (wid, cell) in &meta.waypoints {
            let wp_backing = rt.create_table()?;
            wp_backing.raw_set(rt, "x", cell.x)?;
            wp_backing.raw_set(rt, "y", cell.y)?;
            let wp_proxy = options::protect_mission_table(rt, wp_backing)?;
            handles.mission_forbidden.push(wp_proxy.id());
            waypoints_backing.raw_set(rt, wid.as_str(), wp_proxy)?;
        }
        let waypoints_proxy = options::protect_mission_table(rt, waypoints_backing)?;
        handles.mission_forbidden.push(waypoints_proxy.id());
        mission_backing.raw_set(rt, "waypoints", waypoints_proxy)?;

        let zones_backing = rt.create_table()?;
        for (zid, &(x1, y1, x2, y2)) in &meta.zones {
            let z_backing = rt.create_table()?;
            z_backing.raw_set(rt, "x1", x1)?;
            z_backing.raw_set(rt, "y1", y1)?;
            z_backing.raw_set(rt, "x2", x2)?;
            z_backing.raw_set(rt, "y2", y2)?;
            let z_proxy = options::protect_mission_table(rt, z_backing)?;
            handles.mission_forbidden.push(z_proxy.id());
            zones_backing.raw_set(rt, zid.as_str(), z_proxy)?;
        }
        let zones_proxy = options::protect_mission_table(rt, zones_backing)?;
        handles.mission_forbidden.push(zones_proxy.id());
        mission_backing.raw_set(rt, "zones", zones_proxy)?;

        let objective_fn: Value = fns.raw_get(rt, "objective")?;
        let transmit_fn: Value = fns.raw_get(rt, "transmit")?;
        mission_backing.raw_set(rt, "objective", objective_fn)?;
        mission_backing.raw_set(rt, "transmit", transmit_fn)?;

        let (opt_proxy, mission_proxy) =
            options::install_with_mission(rt, &game, entries, Some(mission_backing))?;
        handles.options = opt_proxy;
        if let Some(mp) = mission_proxy {
            handles.mission_forbidden.push(mp.id());
        }
    } else {
        handles.options = options::install(rt, &game, entries)?;
    }
    let events = rt.create_table()?;
    let mut count: usize = 0;
    if let Some(facts) = batch.facts {
        for event in facts.matching(p.interests) {
            let item = handles.event(rt, w, event, batch.publisher_index)?;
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
    if p.buildings {
        let buildings = rt.create_table()?;
        let mut len: usize = 0;
        let mut truncated = w.objects.len() > SCAN_LIMIT;
        for o in w.objects.values().take(SCAN_LIMIT) {
            if len == ROSTER_LIMIT {
                if live_building(w, o.id).is_some() {
                    truncated = true;
                    break;
                }
            } else if let Some(t) = handles.building(rt, w, o.id)? {
                len += 1;
                buildings.raw_set(rt, len, t)?;
            }
        }
        game.raw_set(rt, "buildings", buildings)?;
        game.raw_set(rt, "buildings_truncated", truncated)?;
    }
    if p.houses {
        let houses = rt.create_table()?;
        for i in 0..w.houses.len() {
            if let Some(ht) = handles.house_table(rt, w, HouseId(i as u8))? {
                houses.raw_set(rt, i + 1, ht)?;
            }
        }
        game.raw_set(rt, "houses", houses)?;
    }
    Ok(handles)
}

fn run_prelude(rt: &mut Runtime, chunk: &CompiledChunk, label: &str) -> Result<(), VmFault> {
    rt.load_main(chunk)?;
    match rt.run(FUEL, &mut Journal::new()) {
        Ok(StepOutcome::Completed) => Ok(()),
        Ok(
            StepOutcome::Paused(_) | StepOutcome::Terminated(TerminationReason::FuelLimitExceeded),
        ) => Err(VmFault::Fuel),
        Ok(StepOutcome::Terminated(_)) => Err(VmFault::Memory),
        _ => Err(VmFault::Runtime(traceback_line(rt, label))),
    }
}

fn traceback_line(rt: &Runtime, label: &str) -> Option<u32> {
    rt.lua_traceback()
        .and_then(|b| std::str::from_utf8(b).ok())
        .and_then(|s| s.split_once(label))
        .and_then(|(_, s)| s.split(':').next()?.parse().ok())
}

// nocite: design: two 32-bit PRNG state lanes
pub(super) fn run(
    w: &World,
    program: &Program,
    batch: Batch<'_>,
    memory: &GameplayMemory,
    prng_seed: [u32; 2],
    prior_prng: Option<[u32; 2]>,
) -> Result<Output, (Fault, Option<String>)> {
    let mut detail = None;
    run_inner(
        w,
        program,
        batch,
        memory,
        prng_seed,
        prior_prng,
        &mut detail,
    )
    .map_err(|fault| (fault, detail))
}

/// A wait must leave at least one instruction for the resumed VM.
fn query_resume_fuel(remaining: u64, spent: u64) -> Result<u64, Fault> {
    remaining
        .checked_sub(spent)
        .and_then(|left| left.checked_sub(QUERY_FUEL_COST))
        .filter(|&left| left > 0)
        .ok_or(Fault::Vm(VmFault::Fuel))
}

#[test]
fn query_resume_fuel_requires_a_positive_balance() {
    let spent = FUEL - QUERY_FUEL_COST;
    assert_eq!(query_resume_fuel(FUEL, spent - 1), Ok(1));
    for used in [spent, spent + 1, u64::MAX] {
        assert_eq!(query_resume_fuel(FUEL, used), Err(Fault::Vm(VmFault::Fuel)));
    }
}

// nocite: design: two 32-bit PRNG state lanes
fn run_inner(
    w: &World,
    program: &Program,
    batch: Batch<'_>,
    memory: &GameplayMemory,
    prng_seed: [u32; 2],
    prior_prng: Option<[u32; 2]>,
    detail: &mut Option<String>,
) -> Result<Output, Fault> {
    let mut registry = HostRegistry::new();
    if !batch.options.is_empty() || program.mission.is_some() {
        options::register(&mut registry);
    }
    registry.function(QUERY_SYMBOL, NativePolicy::VmLocal, |cx| {
        if cx.arg_count() > MAX_QUERY_ARGS {
            return Ok(NativeReturn::Wait(WaitRequest {
                operation: "gameplay_query_overflow".into(),
                payload: MultiValue::new(),
            }));
        }
        let payload = cx.arguments::<MultiValue>()?;
        Ok(NativeReturn::Wait(WaitRequest {
            operation: QUERY_SYMBOL.into(),
            payload,
        }))
    });

    // Leave cumulative `config.fuel_limit` unset so preludes do not steal user fuel.
    let mut config = Config::default();
    config.fuel_limit = None;
    config.max_objects = MAX_VM_OBJECTS;
    config.max_stack_slots = MAX_VM_STACK_SLOTS;
    config.max_logical_heap = MAX_VM_LOGICAL_HEAP;
    config.max_string_bytes = MAX_VM_STRING_BYTES;

    let mut rt = Runtime::builder()
        .config(config)
        .registry(registry)
        .memory_error_policy(MemoryErrorPolicy::Terminal)
        .build()?;

    let globals = rt.globals();
    let queue = rt.create_table()?;
    globals.raw_set(&mut rt, "_changes", queue.clone())?;
    run_prelude(&mut rt, &PRELUDE, "api:")?;

    // Only install `EXT_PRELUDE` (PRNG, queries, v2 commands) for v2 programs
    // so legacy v1 programs run in a strictly v1-compatible environment.
    let mut mission_fns: Option<Table> = None;
    let prng_tbl = if program.v2 {
        let init_prng = prior_prng.unwrap_or(prng_seed);
        let prng_tbl = rt.create_table()?;
        prng_tbl.raw_set(&mut rt, 1, i64::from(init_prng[0]))?;
        // nocite: design: 1-based Lua indices 2 and 3 for PRNG state lane 1 and touched flag
        prng_tbl.raw_set(&mut rt, 2, i64::from(init_prng[1]))?;
        // nocite: design: 1-based Lua index 3 for PRNG touched flag
        prng_tbl.raw_set(&mut rt, 3, false)?;
        let query_fn = rt.make_closure(QUERY_SYMBOL, ())?;
        globals.raw_set(&mut rt, "_changes", queue.clone())?;
        globals.raw_set(&mut rt, "_prng", prng_tbl.clone())?;
        globals.raw_set(&mut rt, "_query_yield", query_fn)?;
        run_prelude(&mut rt, &EXT_PRELUDE, "api_ext:")?;
        if program.hud {
            globals.raw_set(&mut rt, "_changes", queue.clone())?;
            run_prelude(&mut rt, &HUD_PRELUDE, "api_hud:")?;
        }
        if program.mission.is_some() {
            let fns = rt.create_table()?;
            globals.raw_set(&mut rt, "_changes", queue.clone())?;
            globals.raw_set(&mut rt, "_mission_fns", fns.clone())?;
            run_prelude(&mut rt, &MISSION_PRELUDE, "api_mission:")?;
            mission_fns = Some(fns);
        }
        Some(prng_tbl)
    } else {
        None
    };

    let logs_tbl = rt.create_table()?;
    globals.raw_set(&mut rt, "_logs", logs_tbl.clone())?;
    run_prelude(&mut rt, &LOG_PRELUDE, "log:")?;

    let state_tbl = install_memory(&mut rt, memory)?;
    globals.raw_set(&mut rt, "memory", state_tbl.clone())?;

    let publisher_index = batch.publisher_index;
    let mut handles = install(&mut rt, w, program, batch, mission_fns)?;

    // Execute user script with full `FUEL` budget and Wait API query handling.
    rt.load_main(&program.chunk)?;
    let mut journal = Journal::new();
    let mut remaining_fuel = FUEL;
    let mut last_fuel = rt.fuel_consumed();
    let mut queries_used: usize = 0;

    loop {
        match rt.run(remaining_fuel, &mut journal) {
            Ok(StepOutcome::Completed) => break,
            Ok(StepOutcome::Waiting(key)) => {
                if !program.v2 {
                    return Err(Fault::Query);
                }
                let spent = rt.fuel_consumed().saturating_sub(last_fuel);
                last_fuel = rt.fuel_consumed();
                remaining_fuel = query_resume_fuel(remaining_fuel, spent)?;
                let info = rt.wait(key).ok_or(Fault::Query)?;
                if info.operation != QUERY_SYMBOL || info.payload.len() > MAX_QUERY_ARGS {
                    return Err(Fault::Query);
                }
                // Group validation reads only the argument table. Charge the
                // wait fuel but leave the world-query budget untouched.
                if let [Value::String(op), units] = info.payload.as_slice()
                    && op.to_str(&rt)? == "order_group"
                {
                    let len = group_len(&mut rt, &handles, units)?;
                    rt.complete(key, Completion::Return(vec![Value::Integer(len)]))?;
                    continue;
                }
                if queries_used >= MAX_QUERIES {
                    *detail = Some(format!(
                        "host queries exceeded limit of {MAX_QUERIES} per batch"
                    ));
                    return Err(Fault::Budget);
                }
                queries_used += 1;
                let reply = handle_query(&mut rt, w, &mut handles, info.payload.as_slice())?;
                rt.complete(key, Completion::Return(vec![reply]))?;
            }
            Ok(
                StepOutcome::Paused(_)
                | StepOutcome::Terminated(TerminationReason::FuelLimitExceeded),
            ) => return Err(Fault::Vm(VmFault::Fuel)),
            Ok(StepOutcome::Terminated(_)) => return Err(Fault::Vm(VmFault::Memory)),
            outcome => {
                if let Ok(StepOutcome::LuaError(fault)) = outcome {
                    *detail = options::write_error(&mut rt, fault).map(str::to_owned);
                }
                return Err(Fault::Vm(VmFault::Runtime(traceback_line(
                    &rt,
                    "gameplay:",
                ))));
            }
        }
    }

    // Read PRNG state back (preserving prior_prng if untouched).
    let next_prng = if let Some(ref prng_tbl) = prng_tbl {
        // nocite: design: 1-based Lua index 3 for PRNG touched flag
        let prng_touched: bool = prng_tbl.raw_get(&mut rt, 3).unwrap_or(false);
        if prng_touched {
            let s0: i64 = prng_tbl.raw_get(&mut rt, 1).map_err(|_| Fault::Value)?;
            // nocite: design: 1-based Lua index 2 for PRNG state lane 1
            let s1: i64 = prng_tbl.raw_get(&mut rt, 2).map_err(|_| Fault::Value)?;
            let s0 = u32::try_from(s0).map_err(|_| Fault::Value)?;
            let s1 = u32::try_from(s1).map_err(|_| Fault::Value)?;
            Some([s0, s1])
        } else {
            prior_prng
        }
    } else {
        None
    };

    let mut out = Output {
        memory: GameplayMemory::new(),
        actions: Vec::new(),
        hud: None,
        notice: None,
        logs: Vec::new(),
        prng: next_prng,
    };

    // Preserve exact legacy v1 fault precedence: validate `memory` BEFORE
    // decoding commands for v1 programs. For v2 programs, decode commands
    // first so pending spawn/transform tokens are registered in
    // `handles.pending` before checking that no host handle or token was
    // stored in `memory`.
    let read_saved_memory =
        |rt: &mut Runtime, handles: &Handles| -> Result<GameplayMemory, Fault> {
            let saved: Table = rt
                .globals()
                .raw_get(rt, "memory")
                .map_err(|_| Fault::Vm(VmFault::State))?;
            if saved.id() != state_tbl.id() {
                return Err(Fault::Vm(VmFault::State));
            }
            let mut forbidden: BTreeSet<moonseed::ObjectId> = handles
                .unit_ids
                .keys()
                .chain(handles.building_ids.keys())
                .chain(handles.pending.keys())
                .copied()
                .collect();
            forbidden.insert(queue.id());
            if let Some(options) = &handles.options {
                forbidden.insert(options.id());
            }
            for &id in &handles.mission_forbidden {
                forbidden.insert(id);
            }
            if let Some(ref prng_tbl) = prng_tbl {
                forbidden.insert(prng_tbl.id());
            }
            forbidden.insert(logs_tbl.id());
            Ok(read_memory(rt, &state_tbl, &forbidden, program.v2)?)
        };

    if !program.v2 {
        out.memory = read_saved_memory(&mut rt, &handles)?;
    }

    let mut budgets = BatchBudgets::default();
    let mut tag_sim = TagSim::new(w);
    let mut hud_ops: Vec<HudOp> = Vec::new();
    let mut prev = None;
    while let Some((key, value)) = queue.next(&mut rt, prev.as_ref())? {
        let len = out.actions.len() + usize::from(out.notice.is_some()) + hud_ops.len();
        if len >= COMMAND_LIMIT {
            return Err(Fault::TooMany);
        }
        if !matches!(key, Value::Integer(n) if n == len as i64 + 1) {
            return Err(Fault::Value);
        }
        let Value::Table(t) = value else {
            return Err(Fault::Value);
        };
        decode(
            &mut rt,
            w,
            &mut handles,
            &mut budgets,
            &mut tag_sim,
            &t,
            &mut out,
            &mut hud_ops,
            detail,
        )?;
        prev = Some(key);
    }

    if !hud_ops.is_empty() {
        let publisher = u8::try_from(publisher_index).map_err(|_| Fault::Value)?;
        let mission_rules = program
            .mission_meta()
            .map(glasnost_sim::mission::MissionRuntimeMeta::hud_rules);
        match mod_hud::stage_batch_with_mission(w, publisher, &hud_ops, mission_rules.as_ref()) {
            Ok(staged) => out.hud = Some(staged),
            Err(err) => {
                *detail = Some(err.to_string());
                return Err(map_hud_error(err));
            }
        }
    }

    if program.v2 {
        out.memory = read_saved_memory(&mut rt, &handles)?;
    }
    out.logs = read_logs(&mut rt, &logs_tbl);
    Ok(out)
}

// ---------------------------------------------------------------------------
// On-demand bounded queries (Wait API)

/// Distinct positive indices form a dense array iff the largest equals
/// their count. The normal order decoder validates each capability against
/// the snapshot and the pending tokens from earlier commands in this batch.
fn group_len(rt: &mut Runtime, handles: &Handles, value: &Value) -> Result<i64, Fault> {
    let Value::Table(group) = value else {
        return Err(Fault::Value);
    };
    if handles.resolve_any(group).is_some() {
        return Err(Fault::Value);
    }
    let mut prev = None;
    let mut count = 0;
    let mut largest = 0;
    while let Some((key, _)) = group.next(rt, prev.as_ref())? {
        count += 1;
        if count > COMMAND_LIMIT {
            return Err(Fault::TooMany);
        }
        let Value::Integer(index @ 1..) = key else {
            return Err(Fault::Value);
        };
        largest = largest.max(index);
        prev = Some(key);
    }
    if largest != count as i64 {
        return Err(Fault::Value);
    }
    Ok(largest)
}

struct QueryFilter {
    owner: Option<HouseId>,
    ally_of: Option<HouseId>,
    enemy_of: Option<HouseId>,
    kind: Option<Kind>,
    name: Option<String>,
    tag: Option<String>,
    tag_value: Option<TagValue>,
    limit: usize,
}

impl Default for QueryFilter {
    fn default() -> Self {
        Self {
            owner: None,
            ally_of: None,
            enemy_of: None,
            kind: None,
            name: None,
            tag: None,
            tag_value: None,
            limit: MAX_SPATIAL_RESULTS,
        }
    }
}

impl QueryFilter {
    fn matches(&self, w: &World, id: ObjectId, o: &glasnost_sim::world::Object) -> bool {
        if let Some(h) = self.owner
            && o.owner != Some(h)
        {
            return false;
        }
        if let Some(h) = self.ally_of
            && !w.allied(Some(h), o.owner)
        {
            return false;
        }
        if let Some(h) = self.enemy_of
            && !(o.owner.is_some() && !w.allied(Some(h), o.owner))
        {
            return false;
        }
        if let Some(k) = self.kind
            && o.kind != k
        {
            return false;
        }
        if let Some(ref want) = self.name {
            let actual = crate::scripted::name_of(
                w,
                TypeRef {
                    kind: o.kind,
                    index: o.type_index,
                },
            );
            if !actual.eq_ignore_ascii_case(want) {
                return false;
            }
        }
        if let Some(ref key) = self.tag {
            let Some(val) = w
                .gameplay_ext
                .as_ref()
                .and_then(|g| g.tags.get(&id))
                .and_then(|m| m.get(key))
            else {
                return false;
            };
            if let Some(ref want_val) = self.tag_value
                && val != want_val
            {
                return false;
            }
        }
        true
    }
}

fn parse_query_coord(v: Option<&Value>) -> Result<i32, Fault> {
    let Some(Value::Integer(n)) = v else {
        return Err(Fault::Query);
    };
    let n = i32::try_from(*n).map_err(|_| Fault::Query)?;
    if !(WINDOW_MIN..=WINDOW_MAX).contains(&n) {
        return Err(Fault::Query);
    }
    Ok(n)
}

fn parse_query_house(w: &World, v: Option<&Value>) -> Result<HouseId, Fault> {
    let Some(Value::Integer(n)) = v else {
        return Err(Fault::Query);
    };
    let idx = u8::try_from(*n).map_err(|_| Fault::Query)?;
    if usize::from(idx) >= w.houses.len() {
        return Err(Fault::Query);
    }
    Ok(HouseId(idx))
}

fn parse_tag_value(rt: &Runtime, v: &Value, fault: Fault) -> Result<TagValue, Fault> {
    match v {
        Value::Integer(n) => Ok(TagValue::Int(*n)),
        Value::Boolean(b) => Ok(TagValue::Bool(*b)),
        Value::String(s) => {
            let text = s.to_str(rt).map_err(|_| fault)?;
            if text.len() > MAX_TAG_VALUE_BYTES {
                return Err(fault);
            }
            Ok(TagValue::Text(text.to_owned()))
        }
        _ => Err(fault),
    }
}

fn parse_filter(rt: &mut Runtime, w: &World, v: Option<&Value>) -> Result<QueryFilter, Fault> {
    let mut f = QueryFilter::default();
    let Some(v) = v else {
        return Ok(f);
    };
    if matches!(v, Value::Nil) {
        return Ok(f);
    }
    let Value::Table(tbl) = v else {
        return Err(Fault::Query);
    };
    let mut count: usize = 0;
    let mut prev = None;
    while let Some((k, val)) = tbl.next(rt, prev.as_ref())? {
        count += 1;
        if count > MAX_FILTER_KEYS {
            return Err(Fault::Query);
        }
        let Value::String(ks) = &k else {
            return Err(Fault::Query);
        };
        let key = ks.to_str(rt).map_err(|_| Fault::Query)?;
        match key {
            "owner" => f.owner = Some(parse_query_house(w, Some(&val))?),
            "ally_of" => f.ally_of = Some(parse_query_house(w, Some(&val))?),
            "enemy_of" => f.enemy_of = Some(parse_query_house(w, Some(&val))?),
            "kind" => {
                let Value::String(s) = &val else {
                    return Err(Fault::Query);
                };
                f.kind = Some(match s.to_str(rt).map_err(|_| Fault::Query)? {
                    "infantry" => Kind::Infantry,
                    "vehicle" => Kind::Vehicle,
                    "aircraft" => Kind::Aircraft,
                    "building" => Kind::Building,
                    _ => return Err(Fault::Query),
                });
            }
            "name" => {
                let Value::String(s) = &val else {
                    return Err(Fault::Query);
                };
                let text = s.to_str(rt).map_err(|_| Fault::Query)?;
                if text.is_empty() || text.len() > NAME_BYTES {
                    return Err(Fault::Query);
                }
                f.name = Some(text.to_owned());
            }
            "tag" => {
                let Value::String(s) = &val else {
                    return Err(Fault::Query);
                };
                let text = s.to_str(rt).map_err(|_| Fault::Query)?;
                if text.is_empty() || text.len() > MAX_TAG_KEY_BYTES {
                    return Err(Fault::Query);
                }
                f.tag = Some(text.to_owned());
            }
            "tag_value" => {
                f.tag_value = Some(parse_tag_value(rt, &val, Fault::Query)?);
            }
            "limit" => {
                let Value::Integer(n) = val else {
                    return Err(Fault::Query);
                };
                let lim = usize::try_from(n).map_err(|_| Fault::Query)?;
                if !(1..=MAX_SPATIAL_RESULTS).contains(&lim) {
                    return Err(Fault::Query);
                }
                f.limit = lim;
            }
            _ => return Err(Fault::Query),
        }
        prev = Some(k);
    }
    if f.tag_value.is_some() && f.tag.is_none() {
        return Err(Fault::Query);
    }
    Ok(f)
}

fn collect_in_box<F: Fn(CellXY) -> bool>(
    w: &World,
    bounds: [i32; 4], // nocite: design: bounding box [x1, y1, x2, y2]
    buildings: bool,
    filter: &QueryFilter,
    in_shape: F,
) -> Vec<ObjectId> {
    let [x1, y1, x2, y2] = bounds;
    let mut found = BTreeSet::new();
    for y in y1..=y2 {
        for x in x1..=x2 {
            let c = CellXY::new(x, y);
            if !in_shape(c) || w.cells.cell(c).is_none() {
                continue;
            }
            for layer in [Layer::Ground, Layer::Deck] {
                for &id in w.cells.list(c, layer) {
                    if found.contains(&id) {
                        continue;
                    }
                    let obj = if buildings {
                        live_building(w, id)
                    } else {
                        live_unit(w, id)
                    };
                    if let Some(o) = obj {
                        if !buildings {
                            // A cruising jumpjet keeps its ground-layer listing in
                            // its departure cell while flying; verify its actual
                            // cell against the query bounds and shape.
                            let oc = o.pos.cell();
                            if oc.x < x1 || oc.x > x2 || oc.y < y1 || oc.y > y2 || !in_shape(oc) {
                                continue;
                            }
                        }
                        if filter.matches(w, id, o) {
                            found.insert(id);
                        }
                    }
                }
            }
        }
    }
    if !buildings {
        // Expand by 1 sector in each direction because `air` updates flying
        // sector membership before movement, so a moving aircraft can briefly
        // straddle an adjacent sector boundary.
        let s_min = glasnost_sim::combat::flying::sector(w, CellXY::new(x1, y1));
        let s_max = glasnost_sim::combat::flying::sector(w, CellXY::new(x2, y2));
        for sy in s_min.1.saturating_sub(1)..=s_max.1.saturating_add(1) {
            for sx in s_min.0.saturating_sub(1)..=s_max.0.saturating_add(1) {
                let Some(ids) = w.flying.sectors.get(&(sx, sy)) else {
                    continue;
                };
                for &id in ids {
                    if found.contains(&id) {
                        continue;
                    }
                    let Some(o) = live_unit(w, id) else {
                        continue;
                    };
                    let c = o.pos.cell();
                    if c.x >= x1
                        && c.x <= x2
                        && c.y >= y1
                        && c.y <= y2
                        && in_shape(c)
                        && filter.matches(w, id, o)
                    {
                        found.insert(id);
                    }
                }
            }
        }
    }
    found.into_iter().take(filter.limit).collect()
}

fn materialize_handles(
    rt: &mut Runtime,
    w: &World,
    handles: &mut Handles,
    ids: &[ObjectId],
    buildings: bool,
) -> Result<Value, Fault> {
    let tbl = rt.create_table()?;
    let mut len: usize = 0;
    for &id in ids {
        let h = if buildings {
            handles.building(rt, w, id)?
        } else {
            handles.unit(rt, w, id)?
        };
        if let Some(t) = h {
            len += 1;
            tbl.raw_set(rt, len, t)?;
        }
    }
    Ok(Value::Table(tbl))
}

fn handle_query(
    rt: &mut Runtime,
    w: &World,
    handles: &mut Handles,
    args: &[Value],
) -> Result<Value, Fault> {
    let Some(Value::String(op_s)) = args.first() else {
        return Err(Fault::Query);
    };
    let op = op_s.to_str(rt).map_err(|_| Fault::Query)?.to_owned();
    match op.as_str() {
        "units_in_radius" | "buildings_in_radius" => {
            let buildings = op == "buildings_in_radius";
            let cx = parse_query_coord(args.get(1))?;
            // nocite: design: positional argument indices 2, 3, 4
            let cy = parse_query_coord(args.get(2))?;
            // nocite: design: positional argument index 3 (radius)
            let Some(Value::Integer(r_i64)) = args.get(3) else {
                return Err(Fault::Query);
            };
            let r = i32::try_from(*r_i64).map_err(|_| Fault::Query)?;
            if !(0..=MAX_SPATIAL_RADIUS).contains(&r) {
                return Err(Fault::Query);
            }
            // nocite: design: positional argument index 4 (optional filter)
            let filter = parse_filter(rt, w, args.get(4))?;
            let r2 = i64::from(r) * i64::from(r);
            let ids = collect_in_box(
                w,
                [cx - r, cy - r, cx + r, cy + r],
                buildings,
                &filter,
                |c| {
                    let dx = i64::from(c.x) - i64::from(cx);
                    let dy = i64::from(c.y) - i64::from(cy);
                    dx * dx + dy * dy <= r2
                },
            );
            materialize_handles(rt, w, handles, &ids, buildings)
        }
        "units_in_rect" | "buildings_in_rect" => {
            let buildings = op == "buildings_in_rect";
            let x1 = parse_query_coord(args.get(1))?;
            // nocite: design: positional argument index 2 (y1)
            let y1 = parse_query_coord(args.get(2))?;
            // nocite: design: positional argument index 3 (x2)
            let x2 = parse_query_coord(args.get(3))?;
            // nocite: design: positional argument index 4 (y2)
            let y2 = parse_query_coord(args.get(4))?;
            if x1 > x2 || y1 > y2 {
                return Err(Fault::Query);
            }
            let w_span = i64::from(x2) - i64::from(x1) + 1;
            let h_span = i64::from(y2) - i64::from(y1) + 1;
            if w_span
                .checked_mul(h_span)
                .is_none_or(|a| a > MAX_RECT_CELLS)
            {
                return Err(Fault::Query);
            }
            // nocite: design: positional argument index 5 (optional filter)
            let filter = parse_filter(rt, w, args.get(5))?;
            let ids = collect_in_box(w, [x1, y1, x2, y2], buildings, &filter, |_| true);
            materialize_handles(rt, w, handles, &ids, buildings)
        }
        "units_with_tag" | "buildings_with_tag" => {
            let buildings = op == "buildings_with_tag";
            let Some(Value::String(ks)) = args.get(1) else {
                return Err(Fault::Query);
            };
            let key = ks.to_str(rt).map_err(|_| Fault::Query)?.to_owned();
            if key.is_empty() || key.len() > MAX_TAG_KEY_BYTES {
                return Err(Fault::Query);
            }
            // nocite: design: positional argument index 2 (optional value)
            let want_val = match args.get(2) {
                None | Some(Value::Nil) => None,
                Some(v) => Some(parse_tag_value(rt, v, Fault::Query)?),
            };
            // nocite: design: positional argument index 3 (optional limit)
            let limit = match args.get(3) {
                None | Some(Value::Nil) => MAX_SPATIAL_RESULTS,
                Some(Value::Integer(n)) => {
                    let l = usize::try_from(*n).map_err(|_| Fault::Query)?;
                    if !(1..=MAX_SPATIAL_RESULTS).contains(&l) {
                        return Err(Fault::Query);
                    }
                    l
                }
                _ => return Err(Fault::Query),
            };
            let mut ids = Vec::new();
            if let Some(ext) = w.gameplay_ext.as_ref() {
                for (&id, map) in &ext.tags {
                    if ids.len() >= limit {
                        break;
                    }
                    let Some(val) = map.get(&key) else {
                        continue;
                    };
                    if let Some(ref want) = want_val
                        && val != want
                    {
                        continue;
                    }
                    let alive = if buildings {
                        live_building(w, id).is_some()
                    } else {
                        live_unit(w, id).is_some()
                    };
                    if alive {
                        ids.push(id);
                    }
                }
            }
            materialize_handles(rt, w, handles, &ids, buildings)
        }
        "unit_by_id" | "building_by_id" => {
            let Some(Value::Integer(n)) = args.get(1) else {
                return Err(Fault::Query);
            };
            let Ok(raw) = u32::try_from(*n) else {
                return Ok(Value::Nil);
            };
            let id = ObjectId(raw);
            let h = if op == "building_by_id" {
                handles.building(rt, w, id)?
            } else {
                handles.unit(rt, w, id)?
            };
            Ok(h.map_or(Value::Nil, Value::Table))
        }
        "house" => {
            let h = parse_query_house(w, args.get(1))?;
            Ok(handles
                .house_table(rt, w, h)?
                .map_or(Value::Nil, Value::Table))
        }
        "cell" => {
            let x = parse_query_coord(args.get(1))?;
            // nocite: design: positional argument index 2
            let y = parse_query_coord(args.get(2))?;
            let c = CellXY::new(x, y);
            let t = rt.create_table()?;
            let Some(cell) = w.cells.cell(c) else {
                t.raw_set(rt, "legal", false)?;
                t.raw_set(rt, "usable", false)?;
                return Ok(Value::Table(t));
            };
            t.raw_set(rt, "legal", true)?;
            t.raw_set(rt, "usable", w.cells.usable(c))?;
            t.raw_set(rt, "level", i32::from(cell.level))?;
            t.raw_set(rt, "has_overlay", cell.overlay != NO_OVERLAY)?;
            if let Some((tib, stage)) = resource::resource_at(w, c) {
                // nocite: design: normalize ore_stage to documented 1..=12 range matching game.set_ore
                t.raw_set(rt, "ore_stage", (i32::from(stage) + 1).clamp(1, 12))?;
                t.raw_set(rt, "ore_type", tib as i32)?;
            } else {
                t.raw_set(rt, "ore_stage", 0)?;
            }
            if let Some(bid) = w
                .cells
                .list(c, Layer::Ground)
                .iter()
                .copied()
                .find(|&id| live_building(w, id).is_some())
            {
                t.raw_set(rt, "building_id", i64::from(bid.0))?;
            }
            Ok(Value::Table(t))
        }
        "is_explored" => {
            let h = parse_query_house(w, args.get(1))?;
            // nocite: design: positional argument index 2 (x)
            let x = parse_query_coord(args.get(2))?;
            // nocite: design: positional argument index 3 (y)
            let y = parse_query_coord(args.get(3))?;
            Ok(Value::Boolean(shroud::explored(w, h, CellXY::new(x, y))))
        }
        _ => Err(Fault::Query),
    }
}

// ---------------------------------------------------------------------------
// Command decoding & per-batch budgets

#[derive(Default)]
struct BatchBudgets {
    spawns: usize,
    transforms: usize,
    weapons: usize,
    superweapons: usize,
    shroud_ops: usize,
    terrain_ops: usize,
}

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum SimEntity {
    Live(ObjectId),
    Pending(u16),
}

impl From<TargetRef> for SimEntity {
    fn from(t: TargetRef) -> Self {
        match t {
            TargetRef::Live(id) => Self::Live(id),
            TargetRef::Pending(seq) => Self::Pending(seq),
        }
    }
}

/// Decode-time tag-count simulator that guarantees valid batches never overflow
/// `MAX_TAGGED_OBJECTS` or `MAX_TAGS_PER_OBJECT` (conservatively across fallible
/// transforms and despawns, without double-counting mutually exclusive transform
/// source/replacement pairs).
struct TagSim {
    initialized: bool,
    tags: BTreeMap<SimEntity, BTreeSet<String>>,
    /// Maps every entity to its mutually-exclusive global slot root.
    slot_of: BTreeMap<SimEntity, SimEntity>,
    /// Slot roots pinned for the rest of the batch (e.g., despawned or transformed
    /// tagged entities whose live source may survive if an action skips or fails).
    pinned_slots: BTreeSet<SimEntity>,
}

impl TagSim {
    fn new(_w: &World) -> Self {
        Self {
            initialized: false,
            tags: BTreeMap::new(),
            slot_of: BTreeMap::new(),
            pinned_slots: BTreeSet::new(),
        }
    }

    fn ensure(&mut self, w: &World) {
        if self.initialized {
            return;
        }
        self.initialized = true;
        if let Some(ext) = w.gameplay_ext.as_ref() {
            for (&id, map) in &ext.tags {
                if !map.is_empty() {
                    let e = SimEntity::Live(id);
                    self.tags.insert(e, map.keys().cloned().collect());
                    self.slot_of.insert(e, e);
                }
            }
        }
    }

    fn slot_root(&self, e: SimEntity) -> SimEntity {
        self.slot_of.get(&e).copied().unwrap_or(e)
    }

    fn active_slots(&self) -> BTreeSet<SimEntity> {
        let mut active = self.pinned_slots.clone();
        for (e, keys) in &self.tags {
            if !keys.is_empty() {
                active.insert(self.slot_root(*e));
            }
        }
        active
    }

    fn set_tag(
        &mut self,
        w: &World,
        target: TargetRef,
        key: &str,
        adding: bool,
        detail: &mut Option<String>,
    ) -> Result<(), Fault> {
        self.ensure(w);
        let e = SimEntity::from(target);
        let root = self.slot_root(e);
        if adding {
            let active = self.active_slots();
            if !active.contains(&root) && active.len() >= MAX_TAGGED_OBJECTS {
                *detail = Some(format!(
                    "tagged objects exceeded global limit of {MAX_TAGGED_OBJECTS}"
                ));
                return Err(Fault::Budget);
            }
            let set = self.tags.entry(e).or_default();
            if !set.contains(key) && set.len() >= MAX_TAGS_PER_OBJECT {
                if set.is_empty() {
                    self.tags.remove(&e);
                }
                *detail = Some(format!(
                    "tags per object exceeded limit of {MAX_TAGS_PER_OBJECT}"
                ));
                return Err(Fault::Budget);
            }
            self.slot_of.entry(e).or_insert(root);
            set.insert(key.to_owned());
        } else if let Some(set) = self.tags.get_mut(&e) {
            set.remove(key);
            if set.is_empty() {
                self.tags.remove(&e);
            }
        }
        Ok(())
    }

    fn clear_tags(&mut self, w: &World, target: TargetRef) {
        self.ensure(w);
        self.tags.remove(&SimEntity::from(target));
    }

    fn on_despawn(&mut self, w: &World, target: TargetRef) {
        self.ensure(w);
        // Conservative: do not credit freed capacity on despawn in case an earlier
        // action in the same batch left the target non-live (sinking/crashing/delayed-kill)
        // so `Action::Despawn` skips it while its tags remain on the object.
        let e = SimEntity::from(target);
        let root = self.slot_root(e);
        if self.tags.get(&e).is_some_and(|s| !s.is_empty()) {
            self.pinned_slots.insert(root);
        }
    }

    fn on_transform(&mut self, w: &World, src: TargetRef, dst_seq: u16) {
        self.ensure(w);
        let src_e = SimEntity::from(src);
        let dst_e = SimEntity::Pending(dst_seq);
        let root = self.slot_root(src_e);
        // `dst_e` and `src_e` are mutually exclusive in `w.gameplay_ext.tags` at apply
        // time, so they share one global slot root (`root`) instead of double-counting.
        self.slot_of.insert(dst_e, root);
        if let Some(keys) = self.tags.get(&src_e).cloned()
            && !keys.is_empty()
        {
            self.tags.insert(dst_e, keys);
            // Pin `root` because a failed transform leaves `src_e`'s tags intact even
            // if the script subsequently calls `clear_tags(dst_e)`.
            self.pinned_slots.insert(root);
        }
    }
}

fn req_i32(v: &Value) -> Result<i32, Fault> {
    let Value::Integer(n) = v else {
        return Err(Fault::Value);
    };
    i32::try_from(*n).map_err(|_| Fault::Value)
}

fn req_bool(v: &Value) -> Result<bool, Fault> {
    let Value::Boolean(b) = v else {
        return Err(Fault::Value);
    };
    Ok(*b)
}

fn opt_bool(v: &Value, default: bool) -> Result<bool, Fault> {
    match v {
        Value::Nil => Ok(default),
        Value::Boolean(b) => Ok(*b),
        _ => Err(Fault::Value),
    }
}

fn req_str<'a>(rt: &'a Runtime, v: &Value, max: usize) -> Result<&'a str, Fault> {
    let Value::String(s) = v else {
        return Err(Fault::Value);
    };
    let text = s.to_str(rt).map_err(|_| Fault::Value)?;
    if text.is_empty() || text.len() > max {
        return Err(Fault::Value);
    }
    Ok(text)
}

fn req_house(w: &World, v: &Value) -> Result<HouseId, Fault> {
    let n = req_i32(v)?;
    let idx = u8::try_from(n).map_err(|_| Fault::Value)?;
    let h = HouseId(idx);
    if !valid_house(w, h) {
        return Err(Fault::Value);
    }
    Ok(h)
}

fn req_player_house(w: &World, v: &Value) -> Result<HouseId, Fault> {
    let n = req_i32(v)?;
    let idx = u8::try_from(n).map_err(|_| Fault::Value)?;
    let h = HouseId(idx);
    if !valid_player_house(w, h) {
        return Err(Fault::Value);
    }
    Ok(h)
}

fn req_legal_cell(w: &World, vx: &Value, vy: &Value) -> Result<CellXY, Fault> {
    let c = CellXY::new(req_i32(vx)?, req_i32(vy)?);
    if w.cells.cell(c).is_none() {
        return Err(Fault::Value);
    }
    Ok(c)
}

fn req_usable_cell(w: &World, vx: &Value, vy: &Value) -> Result<CellXY, Fault> {
    let c = CellXY::new(req_i32(vx)?, req_i32(vy)?);
    if !w.cells.usable(c) {
        return Err(Fault::Value);
    }
    Ok(c)
}

fn req_window_cell(vx: &Value, vy: &Value) -> Result<CellXY, Fault> {
    let x = req_i32(vx)?;
    let y = req_i32(vy)?;
    if !(WINDOW_MIN..=WINDOW_MAX).contains(&x) || !(WINDOW_MIN..=WINDOW_MAX).contains(&y) {
        return Err(Fault::Value);
    }
    Ok(CellXY::new(x, y))
}

fn req_unit_handle(
    handles: &Handles,
    v: &Value,
) -> Result<(TargetRef, Option<PendingToken>), Fault> {
    let Value::Table(handle) = v else {
        return Err(Fault::Target);
    };
    handles.resolve_unit(handle).ok_or(Fault::Target)
}

fn req_building_handle(
    handles: &Handles,
    v: &Value,
) -> Result<(TargetRef, Option<PendingToken>), Fault> {
    let Value::Table(handle) = v else {
        return Err(Fault::Target);
    };
    handles.resolve_building(handle).ok_or(Fault::Target)
}

fn req_any_handle(handles: &Handles, v: &Value) -> Result<TargetRef, Fault> {
    let Value::Table(handle) = v else {
        return Err(Fault::Target);
    };
    handles.resolve_any(handle).ok_or(Fault::Target)
}

/// Strictly require a currently live mobile unit handle from this batch
/// (never a pending spawn/transform token, building handle, or fake table).
// nocite: design: #634 live mobile unit handles only for HUD attachments
fn req_live_unit_only(handles: &Handles, w: &World, v: &Value) -> Result<ObjectId, Fault> {
    let Value::Table(handle) = v else {
        return Err(Fault::Target);
    };
    let Some(&id) = handles.unit_ids.get(&handle.id()) else {
        return Err(Fault::Target);
    };
    if live_unit(w, id).is_none() {
        return Err(Fault::Target);
    }
    Ok(id)
}

fn map_hud_error(err: HudBatchError) -> Fault {
    match err {
        HudBatchError::BatchLimitExceeded
        | HudBatchError::CategoryLimitExceeded(_)
        | HudBatchError::OfferIdOverflow
        | HudBatchError::DuplicateTransmission => Fault::Budget,
        HudBatchError::InvalidUnit => Fault::Target,
        HudBatchError::Disabled
        | HudBatchError::InactivePublisher
        | HudBatchError::InvalidKey
        | HudBatchError::InvalidLabel
        | HudBatchError::InvalidScope
        | HudBatchError::InvalidRange
        | HudBatchError::InvalidCell
        | HudBatchError::UnsubscribedChoice
        | HudBatchError::ModActionsUnavailable
        | HudBatchError::InvalidChoiceOption
        | HudBatchError::ReservedKey
        | HudBatchError::MissionOnly
        | HudBatchError::UnknownMissionId => Fault::Value,
    }
}

fn parse_hud_key(rt: &Runtime, v: &Value) -> Result<String, Fault> {
    let Value::String(s) = v else {
        return Err(Fault::Value);
    };
    let text = s.to_str(rt).map_err(|_| Fault::Value)?;
    if !mod_hud::valid_key(text) {
        return Err(Fault::Value);
    }
    Ok(text.to_owned())
}

fn parse_hud_label(rt: &Runtime, v: &Value) -> Result<String, Fault> {
    let Value::String(s) = v else {
        return Err(Fault::Value);
    };
    let text = s.to_str(rt).map_err(|_| Fault::Value)?;
    if !mod_hud::valid_label(text) {
        return Err(Fault::Value);
    }
    Ok(text.to_owned())
}

fn parse_hud_scope(rt: &Runtime, w: &World, v: &Value) -> Result<Scope, Fault> {
    match v {
        Value::String(s) => {
            let text = s.to_str(rt).map_err(|_| Fault::Value)?;
            if text == "public" {
                Ok(Scope::Public)
            } else {
                Err(Fault::Value)
            }
        }
        Value::Integer(_) => Ok(Scope::House(req_player_house(w, v)?)),
        _ => Err(Fault::Value),
    }
}

fn parse_hud_u32(v: &Value, min: u32, max: u32) -> Result<u32, Fault> {
    let Value::Integer(n) = v else {
        return Err(Fault::Value);
    };
    let val = u32::try_from(*n).map_err(|_| Fault::Value)?;
    if !(min..=max).contains(&val) {
        return Err(Fault::Value);
    }
    Ok(val)
}

fn parse_hud_u8(v: &Value, min: u8, max: u8) -> Result<u8, Fault> {
    let Value::Integer(n) = v else {
        return Err(Fault::Value);
    };
    let val = u8::try_from(*n).map_err(|_| Fault::Value)?;
    if !(min..=max).contains(&val) {
        return Err(Fault::Value);
    }
    Ok(val)
}

fn parse_hud_color(rt: &Runtime, v: &Value) -> Result<ColorToken, Fault> {
    match req_str(rt, v, MAX_HUD_TOKEN_BYTES)? {
        "accent" => Ok(ColorToken::Accent),
        "good" => Ok(ColorToken::Good),
        "warning" => Ok(ColorToken::Warning),
        "danger" => Ok(ColorToken::Danger),
        "neutral" => Ok(ColorToken::Neutral),
        _ => Err(Fault::Value),
    }
}

fn parse_hud_icon(rt: &Runtime, v: &Value) -> Result<IconToken, Fault> {
    match req_str(rt, v, MAX_HUD_TOKEN_BYTES)? {
        "star" => Ok(IconToken::Star),
        "flag" => Ok(IconToken::Flag),
        "shield" => Ok(IconToken::Shield),
        "bolt" => Ok(IconToken::Bolt),
        "crate" => Ok(IconToken::Crate),
        "clock" => Ok(IconToken::Clock),
        "alert" => Ok(IconToken::Alert),
        "dot" => Ok(IconToken::Dot),
        _ => Err(Fault::Value),
    }
}

fn parse_hud_status(rt: &Runtime, v: &Value) -> Result<ObjectiveStatus, Fault> {
    match req_str(rt, v, MAX_HUD_TOKEN_BYTES)? {
        "active" => Ok(ObjectiveStatus::Active),
        "complete" => Ok(ObjectiveStatus::Complete),
        "failed" => Ok(ObjectiveStatus::Failed),
        _ => Err(Fault::Value),
    }
}

/// Strictly bounded dense array decoder for choice card `options` (`2..=4` unique
/// registered `choice_only` stable action IDs).
// nocite: design: #634 bounded choice options array scan (at most 5 steps)
fn parse_hud_options(
    rt: &mut Runtime,
    w: &World,
    handles: &Handles,
    opt_tbl: &Table,
) -> Result<Vec<u8>, Fault> {
    if handles.resolve_any(opt_tbl).is_some() {
        return Err(Fault::Value);
    }
    let defs = mod_actions::definitions(w).ok_or(Fault::Value)?;
    let mut slots: [Option<u8>; mod_hud::MAX_CHOICE_OPTIONS] = [None; mod_hud::MAX_CHOICE_OPTIONS];
    let mut count: usize = 0;
    let mut prev = None;
    while let Some((k, v)) = opt_tbl.next(rt, prev.as_ref())? {
        count += 1;
        if count > mod_hud::MAX_CHOICE_OPTIONS {
            return Err(Fault::Value);
        }
        let Value::Integer(n) = k else {
            return Err(Fault::Value);
        };
        let Ok(pos) = usize::try_from(n) else {
            return Err(Fault::Value);
        };
        if !(1..=mod_hud::MAX_CHOICE_OPTIONS).contains(&pos) || slots[pos - 1].is_some() {
            return Err(Fault::Value);
        }
        let action_str = req_str(rt, &v, MAX_HUD_ACTION_ID_BYTES)?;
        let action_idx = mod_actions::lookup(w, action_str).ok_or(Fault::Value)?;
        let def = defs
            .actions
            .get(usize::from(action_idx))
            .ok_or(Fault::Value)?;
        if !def.choice_only {
            return Err(Fault::Value);
        }
        slots[pos - 1] = Some(action_idx);
        prev = Some(k);
    }
    if count < mod_hud::MIN_CHOICE_OPTIONS {
        return Err(Fault::Value);
    }
    let mut options = Vec::with_capacity(count);
    let mut seen = 0u64;
    for slot in &slots[..count] {
        let Some(idx) = *slot else {
            return Err(Fault::Value);
        };
        let bit = 1u64 << idx;
        if seen & bit != 0 {
            return Err(Fault::Value);
        }
        seen |= bit;
        options.push(idx);
    }
    Ok(options)
}

#[derive(Clone, Copy)]
enum HudKind {
    Objective,
    Score,
    Resource,
    Timer,
    Choice,
    Ring,
    Badge,
    Bar,
    Marker,
    Ping,
}

impl HudKind {
    const fn max_fields(self) -> usize {
        // nocite: design: #634 exact schema field counts per HUD widget kind
        match self {
            Self::Objective => 4,
            Self::Timer | Self::Choice => 5,
            Self::Badge | Self::Bar | Self::Marker => 6,
            Self::Score | Self::Resource | Self::Ring | Self::Ping => 7,
        }
    }
}

/// Strictly bounded single-pass record validator for `game.hud.set(id, record)`.
/// Rejects unknown keys, extra fields, non-string keys, scalar coercion,
/// nested tables, cycles, and oversized strings without scanning unbounded VM tables.
// nocite: design: #634 bounded declarative HUD record validation
#[allow(clippy::too_many_lines)]
fn decode_hud_set(
    rt: &mut Runtime,
    w: &World,
    handles: &Handles,
    id_val: &Value,
    rec_val: &Value,
) -> Result<HudOp, Fault> {
    let id = parse_hud_key(rt, id_val)?;
    let Value::Table(rec) = rec_val else {
        return Err(Fault::Value);
    };
    if handles.resolve_any(rec).is_some() {
        return Err(Fault::Value);
    }
    let kind_val: Value = rec.raw_get(rt, "kind")?;
    let hud_kind = match req_str(rt, &kind_val, MAX_HUD_TOKEN_BYTES)? {
        "objective" => HudKind::Objective,
        "score" => HudKind::Score,
        "resource" => HudKind::Resource,
        "timer" => HudKind::Timer,
        "choice" => HudKind::Choice,
        "ring" => HudKind::Ring,
        "badge" => HudKind::Badge,
        "bar" => HudKind::Bar,
        "marker" => HudKind::Marker,
        "ping" => HudKind::Ping,
        _ => return Err(Fault::Value),
    };

    let max_fields = hud_kind.max_fields();
    let mut scope: Option<Scope> = None;
    let mut label: Option<String> = None;
    let mut status: Option<ObjectiveStatus> = None;
    let mut value: Option<u32> = None;
    let mut cap: Option<u32> = None;
    let mut house: Option<HouseId> = None;
    let mut color: Option<ColorToken> = None;
    let mut icon: Option<IconToken> = None;
    let mut ticks: Option<u32> = None;
    let mut options_tbl: Option<Table> = None;
    let mut x: Option<i32> = None;
    let mut y: Option<i32> = None;
    let mut radius: Option<u8> = None;
    let mut progress: Option<u8> = None;
    let mut unit: Option<ObjectId> = None;
    let mut pips: Option<u8> = None;

    let mut count: usize = 0;
    let mut prev = None;
    while let Some((k, v)) = rec.next(rt, prev.as_ref())? {
        count += 1;
        if count > max_fields {
            return Err(Fault::Value);
        }
        let Value::String(ks) = &k else {
            return Err(Fault::Value);
        };
        let field = ks.to_str(rt).map_err(|_| Fault::Value)?;
        if field.len() > MAX_HUD_TOKEN_BYTES {
            return Err(Fault::Value);
        }
        match (hud_kind, field) {
            (_, "kind") => {}
            (_, "scope") => scope = Some(parse_hud_scope(rt, w, &v)?),
            (
                HudKind::Objective
                | HudKind::Score
                | HudKind::Resource
                | HudKind::Timer
                | HudKind::Choice,
                "label",
            ) => label = Some(parse_hud_label(rt, &v)?),
            (HudKind::Objective, "status") => status = Some(parse_hud_status(rt, &v)?),
            (HudKind::Score | HudKind::Resource | HudKind::Bar, "value") => {
                value = Some(parse_hud_u32(&v, 0, mod_hud::MAX_VALUE)?);
            }
            (HudKind::Score | HudKind::Resource | HudKind::Bar, "cap") => {
                cap = Some(parse_hud_u32(&v, mod_hud::MIN_CAP, mod_hud::MAX_VALUE)?);
            }
            (HudKind::Score, "house") => house = Some(req_player_house(w, &v)?),
            (
                HudKind::Score
                | HudKind::Resource
                | HudKind::Timer
                | HudKind::Ring
                | HudKind::Badge
                | HudKind::Bar
                | HudKind::Marker
                | HudKind::Ping,
                "color",
            ) => color = Some(parse_hud_color(rt, &v)?),
            (HudKind::Resource | HudKind::Badge | HudKind::Marker | HudKind::Ping, "icon") => {
                icon = Some(parse_hud_icon(rt, &v)?);
            }
            (HudKind::Timer | HudKind::Choice | HudKind::Ping, "ticks") => {
                ticks = Some(parse_hud_u32(&v, 1, mod_hud::MAX_TICKS)?);
            }
            (HudKind::Choice, "options") => {
                let Value::Table(tbl) = v else {
                    return Err(Fault::Value);
                };
                options_tbl = Some(tbl);
            }
            (HudKind::Ring | HudKind::Marker | HudKind::Ping, "x") => x = Some(req_i32(&v)?),
            (HudKind::Ring | HudKind::Marker | HudKind::Ping, "y") => y = Some(req_i32(&v)?),
            (HudKind::Ring, "radius") => {
                radius = Some(parse_hud_u8(
                    &v,
                    mod_hud::MIN_RING_RADIUS,
                    mod_hud::MAX_RING_RADIUS,
                )?);
            }
            (HudKind::Ring, "progress") => {
                progress = Some(parse_hud_u8(&v, 0, mod_hud::MAX_RING_PROGRESS)?);
            }
            (HudKind::Badge | HudKind::Bar, "unit") => {
                unit = Some(req_live_unit_only(handles, w, &v)?);
            }
            (HudKind::Badge, "pips") => {
                pips = Some(parse_hud_u8(
                    &v,
                    mod_hud::MIN_BADGE_PIPS,
                    mod_hud::MAX_BADGE_PIPS,
                )?);
            }
            _ => return Err(Fault::Value),
        }
        prev = Some(k);
    }

    let scope = scope.ok_or(Fault::Value)?;
    let kind = match hud_kind {
        HudKind::Objective => RecordKindInput::Objective(Objective {
            label: label.ok_or(Fault::Value)?,
            status: status.ok_or(Fault::Value)?,
        }),
        HudKind::Score => {
            let value = value.ok_or(Fault::Value)?;
            if let Some(c) = cap
                && value > c
            {
                return Err(Fault::Value);
            }
            RecordKindInput::Score {
                label: label.ok_or(Fault::Value)?,
                value,
                cap,
                house,
                color: color.unwrap_or_default(),
            }
        }
        HudKind::Resource => {
            let value = value.ok_or(Fault::Value)?;
            if let Some(c) = cap
                && value > c
            {
                return Err(Fault::Value);
            }
            RecordKindInput::Resource {
                label: label.ok_or(Fault::Value)?,
                icon: icon.ok_or(Fault::Value)?,
                value,
                cap,
                color: color.unwrap_or_default(),
            }
        }
        HudKind::Timer => RecordKindInput::Timer {
            label: label.ok_or(Fault::Value)?,
            remaining: ticks.ok_or(Fault::Value)?,
            color: color.unwrap_or_default(),
        },
        HudKind::Choice => {
            let opt_tbl = options_tbl.ok_or(Fault::Value)?;
            let options = parse_hud_options(rt, w, handles, &opt_tbl)?;
            RecordKindInput::Choice {
                label: label.ok_or(Fault::Value)?,
                remaining: ticks.ok_or(Fault::Value)?,
                options,
            }
        }
        HudKind::Ring => {
            let cell = CellXY::new(x.ok_or(Fault::Value)?, y.ok_or(Fault::Value)?);
            if !w.cells.usable(cell) {
                return Err(Fault::Value);
            }
            RecordKindInput::Ring {
                cell,
                radius: radius.ok_or(Fault::Value)?,
                color: color.ok_or(Fault::Value)?,
                progress,
            }
        }
        HudKind::Badge => RecordKindInput::Badge {
            unit: unit.ok_or(Fault::Target)?,
            icon: icon.ok_or(Fault::Value)?,
            pips,
            color: color.unwrap_or_default(),
        },
        HudKind::Bar => {
            let unit = unit.ok_or(Fault::Target)?;
            let value = value.ok_or(Fault::Value)?;
            let cap = cap.ok_or(Fault::Value)?;
            if value > cap {
                return Err(Fault::Value);
            }
            RecordKindInput::Bar {
                unit,
                value,
                cap,
                color: color.unwrap_or_default(),
            }
        }
        HudKind::Marker => {
            let cell = CellXY::new(x.ok_or(Fault::Value)?, y.ok_or(Fault::Value)?);
            if !w.cells.usable(cell) {
                return Err(Fault::Value);
            }
            RecordKindInput::Marker {
                cell,
                icon: icon.ok_or(Fault::Value)?,
                color: color.unwrap_or_default(),
            }
        }
        HudKind::Ping => {
            let cell = CellXY::new(x.ok_or(Fault::Value)?, y.ok_or(Fault::Value)?);
            if !w.cells.usable(cell) {
                return Err(Fault::Value);
            }
            RecordKindInput::Ping {
                cell,
                icon: icon.ok_or(Fault::Value)?,
                remaining: ticks.ok_or(Fault::Value)?,
                color: color.unwrap_or_default(),
            }
        }
    };

    Ok(HudOp::Set {
        id,
        record: RecordInput { scope, kind },
    })
}

#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
fn decode(
    rt: &mut Runtime,
    w: &World,
    handles: &mut Handles,
    budgets: &mut BatchBudgets,
    tag_sim: &mut TagSim,
    t: &Table,
    out: &mut Output,
    hud_ops: &mut Vec<HudOp>,
    detail: &mut Option<String>,
) -> Result<(), Fault> {
    let tag: moonseed::LuaString = t.raw_get(rt, 1).map_err(|_| Fault::Value)?;
    // nocite: design: positional argument 2 of the trusted API prelude
    let a2: Value = t.raw_get(rt, 2)?;
    // nocite: design: positional argument 3 of the trusted API prelude
    let a3: Value = t.raw_get(rt, 3)?;
    // nocite: design: positional argument 4 of the trusted API prelude
    let a4: Value = t.raw_get(rt, 4)?;
    // nocite: design: positional argument 5 of the trusted API prelude
    let a5: Value = t.raw_get(rt, 5)?;
    // nocite: design: positional argument 6 of the trusted API prelude
    let a6: Value = t.raw_get(rt, 6)?;
    // nocite: design: positional argument 7 of the trusted API prelude
    let a7: Value = t.raw_get(rt, 7)?;
    let name = tag.to_str(rt).map_err(|_| Fault::Value)?.to_owned();
    if !handles.v2
        && !matches!(
            name.as_str(),
            "notify" | "health" | "repair" | "speed" | "armour" | "firepower"
        )
    {
        return Err(Fault::Value);
    }

    match name.as_str() {
        "notify" => {
            let Value::String(s) = a2 else {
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
        }
        "health" | "repair" | "speed" | "armour" | "firepower" => {
            let (target, pending) = req_unit_handle(handles, &a2)?;
            let n = req_i32(&a3)?;
            let change = match name.as_str() {
                "health" => Change::Health(n),
                "repair" => Change::Repair(n),
                "speed" => Change::Speed(n),
                "armour" => Change::Armour(n),
                "firepower" => Change::Firepower(n),
                _ => unreachable!(),
            };
            match (target, pending) {
                (TargetRef::Live(id), _) => {
                    if !change.valid(w, id) {
                        return Err(Fault::Value);
                    }
                }
                (TargetRef::Pending(_), Some(tok)) => {
                    let ok = match change {
                        Change::Health(hp) => (1..=tok.max_health).contains(&hp),
                        Change::Repair(amt) => amt > 0,
                        // nocite: design: bounded gameplay bonus percentage range
                        Change::Speed(p) | Change::Firepower(p) | Change::Armour(p) => {
                            (25..=300).contains(&p)
                                && (!matches!(change, Change::Speed(_)) || tok.speed_supported)
                        }
                    };
                    if !ok {
                        return Err(Fault::Value);
                    }
                }
                _ => return Err(Fault::Target),
            }
            out.actions.push(Action::UnitChange { target, change });
        }
        "bldg_health" => {
            let (target, pending) = req_building_handle(handles, &a2)?;
            let hp = req_i32(&a3)?;
            let max_hp = match (target, pending) {
                (TargetRef::Live(id), _) => {
                    if live_building(w, id).is_none() {
                        return Err(Fault::Target);
                    }
                    damage::strength(w, id)
                }
                (_, Some(tok)) => tok.max_health,
                _ => return Err(Fault::Target),
            };
            if !(1..=max_hp).contains(&hp) {
                return Err(Fault::Value);
            }
            out.actions.push(Action::BuildingHealth { target, hp });
        }
        "bldg_repair" => {
            let (target, _) = req_building_handle(handles, &a2)?;
            let amount = req_i32(&a3)?;
            if amount <= 0 {
                return Err(Fault::Value);
            }
            if let TargetRef::Live(id) = target {
                let Some(b) = live_building(w, id) else {
                    return Err(Fault::Target);
                };
                if damage::strength(w, id) < b.health {
                    return Err(Fault::Value);
                }
            }
            out.actions.push(Action::BuildingRepair { target, amount });
        }
        "spawn_unit" => {
            if budgets.spawns >= MAX_SPAWNS_PER_BATCH {
                *detail = Some(format!(
                    "spawn_unit exceeded spawn limit of {MAX_SPAWNS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let Value::Table(tok) = a2 else {
                return Err(Fault::Value);
            };
            let type_name = req_str(rt, &a3, NAME_BYTES)?;
            let (kind, type_index) = resolve_mobile_type(w, type_name).ok_or(Fault::Value)?;
            let owner = req_house(w, &a4)?;
            let cell = req_usable_cell(w, &a5, &a6)?;
            let facing = match a7 {
                Value::Nil => 0u8,
                _ => {
                    let f = req_i32(&a7)?;
                    u8::try_from(f).map_err(|_| Fault::Value)?
                }
            };
            let max_hp = w
                .rules()
                .unit(kind, type_index)
                .map_or(1, |u| u.strength)
                .max(1);
            let spd = type_speed_supported(w, kind, type_index);
            let seq = handles.register_pending(&tok, false, max_hp, spd)?;
            budgets.spawns += 1;
            out.actions.push(Action::SpawnUnit {
                seq,
                kind,
                type_index,
                owner,
                cell,
                facing,
            });
        }
        "spawn_building" => {
            if budgets.spawns >= MAX_SPAWNS_PER_BATCH {
                *detail = Some(format!(
                    "spawn_building exceeded spawn limit of {MAX_SPAWNS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let Value::Table(tok) = a2 else {
                return Err(Fault::Value);
            };
            let type_name = req_str(rt, &a3, NAME_BYTES)?;
            let type_index = resolve_building_type(w, type_name).ok_or(Fault::Value)?;
            let owner = req_house(w, &a4)?;
            let cell = req_usable_cell(w, &a5, &a6)?;
            let instant = opt_bool(&a7, false)?;
            // Validate dimensions and every foundation cell are inside the usable area
            // without allocating a foundation Vec (prevents OOM on huge mod foundations).
            if !glasnost_sim::econ::placement::foundation_fits_usable(w, type_index, cell) {
                return Err(Fault::Value);
            }
            let max_hp = w
                .rules()
                .buildings
                .get(type_index as usize)
                .map_or(1, |b| b.strength)
                .max(1);
            let seq = handles.register_pending(&tok, true, max_hp, false)?;
            budgets.spawns += 1;
            out.actions.push(Action::SpawnBuilding {
                seq,
                type_index,
                owner,
                cell,
                instant,
            });
        }
        "despawn_unit" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            tag_sim.on_despawn(w, target);
            out.actions.push(Action::Despawn {
                target,
                building: false,
            });
        }
        "despawn_bldg" => {
            let (target, _) = req_building_handle(handles, &a2)?;
            tag_sim.on_despawn(w, target);
            out.actions.push(Action::Despawn {
                target,
                building: true,
            });
        }
        "transform_unit" => {
            if budgets.transforms >= MAX_TRANSFORMS_PER_BATCH {
                *detail = Some(format!(
                    "transform_unit exceeded transform limit of {MAX_TRANSFORMS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let Value::Table(tok) = a2 else {
                return Err(Fault::Value);
            };
            let (target, _) = req_unit_handle(handles, &a3)?;
            let type_name = req_str(rt, &a4, NAME_BYTES)?;
            let (new_kind, new_type) = resolve_mobile_type(w, type_name).ok_or(Fault::Value)?;
            let max_hp = w
                .rules()
                .unit(new_kind, new_type)
                .map_or(1, |u| u.strength)
                .max(1);
            let spd = type_speed_supported(w, new_kind, new_type);
            let seq = handles.register_pending(&tok, false, max_hp, spd)?;
            tag_sim.on_transform(w, target, seq);
            budgets.transforms += 1;
            out.actions.push(Action::TransformUnit {
                seq,
                target,
                new_kind,
                new_type,
            });
        }
        "transform_bldg" => {
            if budgets.transforms >= MAX_TRANSFORMS_PER_BATCH {
                *detail = Some(format!(
                    "transform_bldg exceeded transform limit of {MAX_TRANSFORMS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let Value::Table(tok) = a2 else {
                return Err(Fault::Value);
            };
            let (target, _) = req_building_handle(handles, &a3)?;
            let type_name = req_str(rt, &a4, NAME_BYTES)?;
            let new_type = resolve_building_type(w, type_name).ok_or(Fault::Value)?;
            let max_hp = w
                .rules()
                .buildings
                .get(new_type as usize)
                .map_or(1, |b| b.strength)
                .max(1);
            let seq = handles.register_pending(&tok, true, max_hp, false)?;
            tag_sim.on_transform(w, target, seq);
            budgets.transforms += 1;
            out.actions.push(Action::TransformBuilding {
                seq,
                target,
                new_type,
            });
        }
        "unit_owner" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            let owner = req_house(w, &a3)?;
            out.actions.push(Action::SetUnitOwner { target, owner });
        }
        "bldg_owner" => {
            let (target, _) = req_building_handle(handles, &a2)?;
            let owner = req_house(w, &a3)?;
            out.actions.push(Action::SetBuildingOwner { target, owner });
        }
        "order_move" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            let cell = req_window_cell(&a3, &a4)?;
            out.actions.push(Action::UnitOrder {
                target,
                order: ScriptOrder::Move(cell),
            });
        }
        "order_attack_move" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            let cell = req_window_cell(&a3, &a4)?;
            out.actions.push(Action::UnitOrder {
                target,
                order: ScriptOrder::AttackMove(cell),
            });
        }
        "order_attack" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            let victim = req_any_handle(handles, &a3)?;
            out.actions.push(Action::UnitOrder {
                target,
                order: ScriptOrder::AttackObject(victim),
            });
        }
        "order_attack_cell" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            let cell = req_window_cell(&a3, &a4)?;
            out.actions.push(Action::UnitOrder {
                target,
                order: ScriptOrder::AttackCell(cell),
            });
        }
        "order_stop" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            out.actions.push(Action::UnitOrder {
                target,
                order: ScriptOrder::Stop,
            });
        }
        "order_deploy" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            out.actions.push(Action::UnitOrder {
                target,
                order: ScriptOrder::Deploy,
            });
        }
        "order_guard" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            out.actions.push(Action::UnitOrder {
                target,
                order: ScriptOrder::Guard,
            });
        }
        "order_scatter" => {
            let (target, _) = req_unit_handle(handles, &a2)?;
            out.actions.push(Action::UnitOrder {
                target,
                order: ScriptOrder::Scatter,
            });
        }
        "add_credits" | "set_credits" => {
            let set = name == "set_credits";
            let house = req_house(w, &a2)?;
            let amount = req_i32(&a3)?;
            if set && !(0..=MAX_CREDITS).contains(&amount) {
                return Err(Fault::Value);
            }
            if !set && !(-MAX_CREDITS..=MAX_CREDITS).contains(&amount) {
                return Err(Fault::Value);
            }
            out.actions.push(Action::Credits { house, amount, set });
        }
        "set_power" | "add_power" => {
            let set = name == "set_power";
            let house = req_house(w, &a2)?;
            let output = req_i32(&a3)?;
            let drain = req_i32(&a4)?;
            if !(-POWER_OFFSET_LIMIT..=POWER_OFFSET_LIMIT).contains(&output)
                || !(-POWER_OFFSET_LIMIT..=POWER_OFFSET_LIMIT).contains(&drain)
            {
                return Err(Fault::Value);
            }
            out.actions.push(Action::PowerOffset {
                house,
                output,
                drain,
                set,
            });
        }
        "set_ally" => {
            let a = req_house(w, &a2)?;
            let b = req_house(w, &a3)?;
            if a == b {
                return Err(Fault::Value);
            }
            let allied = req_bool(&a4)?;
            let mutual = opt_bool(&a5, true)?;
            out.actions.push(Action::SetAlly {
                a,
                b,
                allied,
                mutual,
            });
        }
        "trigger_weapon" => {
            if budgets.weapons >= MAX_WEAPONS_PER_BATCH {
                *detail = Some(format!(
                    "trigger_weapon exceeded weapon limit of {MAX_WEAPONS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let wname = req_str(rt, &a2, NAME_BYTES)?;
            let &weapon = w
                .rules()
                .combat
                .weapon_index
                .get(wname)
                .ok_or(Fault::Value)?;
            if !glasnost_sim::gameplay::trigger_weapon_supported(w, weapon, false) {
                *detail = Some(format!(
                    "trigger_weapon: weapon '{wname}' uses an unsupported special warhead"
                ));
                return Err(Fault::Value);
            }
            let cell = req_legal_cell(w, &a3, &a4)?;
            let owner = match a5 {
                Value::Nil => None,
                _ => Some(req_house(w, &a5)?),
            };
            budgets.weapons += 1;
            out.actions.push(Action::TriggerWeaponCell {
                weapon,
                cell,
                owner,
            });
        }
        "trigger_weapon_on" => {
            if budgets.weapons >= MAX_WEAPONS_PER_BATCH {
                *detail = Some(format!(
                    "trigger_weapon_on exceeded weapon limit of {MAX_WEAPONS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let wname = req_str(rt, &a2, NAME_BYTES)?;
            let &weapon = w
                .rules()
                .combat
                .weapon_index
                .get(wname)
                .ok_or(Fault::Value)?;
            if !glasnost_sim::gameplay::trigger_weapon_supported(w, weapon, true) {
                *detail = Some(format!(
                    "trigger_weapon_on: weapon '{wname}' uses a firer-dependent special warhead unsupported by scripted triggers"
                ));
                return Err(Fault::Value);
            }
            let target = req_any_handle(handles, &a3)?;
            let owner = match a4 {
                Value::Nil => None,
                _ => Some(req_house(w, &a4)?),
            };
            budgets.weapons += 1;
            out.actions.push(Action::TriggerWeaponTarget {
                weapon,
                target,
                owner,
            });
        }
        "trigger_superweapon" => {
            if budgets.superweapons >= MAX_SUPERWEAPONS_PER_BATCH {
                *detail = Some(format!(
                    "trigger_superweapon exceeded superweapon limit of {MAX_SUPERWEAPONS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let sw_name = req_str(rt, &a2, NAME_BYTES)?;
            let sw = resolve_superweapon(w, sw_name).ok_or(Fault::Value)?;
            let house = req_house(w, &a3)?;
            let cell = req_legal_cell(w, &a4, &a5)?;
            let kind = w.rules().superweapons.types[sw as usize].kind;
            let source = match (kind, &a6, &a7) {
                (Some(SwKind::Chrono | SwKind::ChronoWarp), _, _) => {
                    Some(req_legal_cell(w, &a6, &a7)?)
                }
                (_, Value::Nil, Value::Nil) => None,
                _ => Some(req_legal_cell(w, &a6, &a7)?),
            };
            budgets.superweapons += 1;
            out.actions.push(Action::TriggerSuperweapon {
                sw,
                house,
                cell,
                source,
            });
        }
        "trigger_paradrop" => {
            if budgets.superweapons >= MAX_SUPERWEAPONS_PER_BATCH {
                *detail = Some(format!(
                    "trigger_paradrop exceeded superweapon/paradrop limit of {MAX_SUPERWEAPONS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let house = req_house(w, &a2)?;
            let cell = req_usable_cell(w, &a3, &a4)?;
            let american = opt_bool(&a5, false)?;
            budgets.superweapons += 1;
            out.actions.push(Action::TriggerParadrop {
                house,
                cell,
                american,
            });
        }
        "reveal_area" | "shroud_area" => {
            if budgets.shroud_ops >= MAX_SHROUD_OPS_PER_BATCH {
                *detail = Some(format!(
                    "{name} exceeded shroud/reveal limit of {MAX_SHROUD_OPS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let house = req_house(w, &a2)?;
            let cell = req_legal_cell(w, &a3, &a4)?;
            let radius = req_i32(&a5)?;
            if !(1..=MAX_SHROUD_RADIUS).contains(&radius) {
                return Err(Fault::Value);
            }
            budgets.shroud_ops += 1;
            out.actions.push(if name == "reveal_area" {
                Action::RevealArea {
                    house,
                    cell,
                    radius,
                }
            } else {
                Action::ShroudArea {
                    house,
                    cell,
                    radius,
                }
            });
        }
        "reveal_map" | "shroud_map" => {
            if budgets.shroud_ops >= MAX_SHROUD_OPS_PER_BATCH {
                *detail = Some(format!(
                    "{name} exceeded shroud/reveal limit of {MAX_SHROUD_OPS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let house = req_house(w, &a2)?;
            budgets.shroud_ops += 1;
            out.actions.push(if name == "reveal_map" {
                Action::RevealMap { house }
            } else {
                Action::ShroudMap { house }
            });
        }
        "set_ore" => {
            if budgets.terrain_ops >= MAX_TERRAIN_OPS_PER_BATCH {
                *detail = Some(format!(
                    "set_ore exceeded terrain/ore/overlay limit of {MAX_TERRAIN_OPS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let cell = req_usable_cell(w, &a2, &a3)?;
            let stage = req_i32(&a4)?;
            // nocite: design: ore stage 0 clears, 1..=12 sets bales
            if !(0..=12).contains(&stage) {
                return Err(Fault::Value);
            }
            let tiberium = if stage == 0 {
                if !matches!(a5, Value::Nil) {
                    let t = usize::try_from(req_i32(&a5)?).map_err(|_| Fault::Value)?;
                    if t >= w.rules().econ.resource.tiberiums.len() {
                        return Err(Fault::Value);
                    }
                    t
                } else {
                    0
                }
            } else {
                let t = match a5 {
                    Value::Nil => 0,
                    _ => usize::try_from(req_i32(&a5)?).map_err(|_| Fault::Value)?,
                };
                if t >= w.rules().econ.resource.tiberiums.len() {
                    return Err(Fault::Value);
                }
                t
            };
            budgets.terrain_ops += 1;
            out.actions.push(Action::SetOre {
                cell,
                stage: stage as u8,
                tiberium,
            });
        }
        "clear_overlay" => {
            if budgets.terrain_ops >= MAX_TERRAIN_OPS_PER_BATCH {
                *detail = Some(format!(
                    "clear_overlay exceeded terrain/ore/overlay limit of {MAX_TERRAIN_OPS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let cell = req_usable_cell(w, &a2, &a3)?;
            budgets.terrain_ops += 1;
            out.actions.push(Action::ClearOverlay { cell });
        }
        "set_terrain" => {
            if budgets.terrain_ops >= MAX_TERRAIN_OPS_PER_BATCH {
                *detail = Some(format!(
                    "set_terrain exceeded terrain/ore/overlay limit of {MAX_TERRAIN_OPS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let cell = req_usable_cell(w, &a2, &a3)?;
            let tname = req_str(rt, &a4, NAME_BYTES)?;
            let type_index =
                glasnost_sim::objects::type_index(w.rules(), Kind::Terrain, tname.as_bytes())
                    .ok_or(Fault::Value)?;
            budgets.terrain_ops += 1;
            out.actions.push(Action::SetTerrain { cell, type_index });
        }
        "clear_terrain" => {
            if budgets.terrain_ops >= MAX_TERRAIN_OPS_PER_BATCH {
                *detail = Some(format!(
                    "clear_terrain exceeded terrain/ore/overlay limit of {MAX_TERRAIN_OPS_PER_BATCH} per batch"
                ));
                return Err(Fault::Budget);
            }
            let cell = req_usable_cell(w, &a2, &a3)?;
            budgets.terrain_ops += 1;
            out.actions.push(Action::ClearTerrain { cell });
        }
        "defeat_house" => {
            let house = req_player_house(w, &a2)?;
            let destroy_units = opt_bool(&a3, true)?;
            out.actions.push(Action::DefeatHouse {
                house,
                destroy_units,
            });
        }
        "declare_winner" => {
            let mut winners = Vec::new();
            match a2 {
                Value::Integer(_) => {
                    winners.push(req_player_house(w, &a2)?);
                }
                Value::Table(tbl) => {
                    let mut slots: [Option<HouseId>; MAX_WINNER_LIST] = [None; MAX_WINNER_LIST];
                    let mut count: usize = 0;
                    let mut prev = None;
                    while let Some((k, v)) = tbl.next(rt, prev.as_ref())? {
                        count += 1;
                        if count > MAX_WINNER_LIST {
                            return Err(Fault::Value);
                        }
                        let Value::Integer(n) = k else {
                            return Err(Fault::Value);
                        };
                        let Ok(pos) = usize::try_from(n) else {
                            return Err(Fault::Value);
                        };
                        if !(1..=MAX_WINNER_LIST).contains(&pos) || slots[pos - 1].is_some() {
                            return Err(Fault::Value);
                        }
                        slots[pos - 1] = Some(req_player_house(w, &v)?);
                        prev = Some(k);
                    }
                    if count == 0 {
                        return Err(Fault::Value);
                    }
                    for slot in &slots[..count] {
                        let Some(h) = *slot else {
                            return Err(Fault::Value);
                        };
                        if !winners.contains(&h) {
                            winners.push(h);
                        }
                    }
                }
                _ => return Err(Fault::Value),
            }
            out.actions.push(Action::DeclareOutcome { winners });
        }
        "declare_draw" => {
            out.actions.push(Action::DeclareOutcome {
                winners: Vec::new(),
            });
        }
        "unit_set_tag" | "bldg_set_tag" => {
            let building = name == "bldg_set_tag";
            let (target, _) = if building {
                req_building_handle(handles, &a2)?
            } else {
                req_unit_handle(handles, &a2)?
            };
            let key = req_str(rt, &a3, MAX_TAG_KEY_BYTES)?.to_owned();
            let value = match a4 {
                Value::Nil => None,
                _ => Some(parse_tag_value(rt, &a4, Fault::Value)?),
            };
            tag_sim.set_tag(w, target, &key, value.is_some(), detail)?;
            out.actions.push(Action::SetTag {
                target,
                building,
                key,
                value,
            });
        }
        "unit_clear_tags" | "bldg_clear_tags" => {
            let building = name == "bldg_clear_tags";
            let (target, _) = if building {
                req_building_handle(handles, &a2)?
            } else {
                req_unit_handle(handles, &a2)?
            };
            tag_sim.clear_tags(w, target);
            out.actions.push(Action::ClearTags { target, building });
        }
        "hud_set" | "hud_remove" | "hud_clear" => {
            if !handles.hud {
                return Err(Fault::Value);
            }
            if hud_ops.len() >= mod_hud::MAX_BATCH_OPS {
                *detail = Some(format!(
                    "HUD commands exceeded limit of {} per batch",
                    mod_hud::MAX_BATCH_OPS
                ));
                return Err(Fault::Budget);
            }
            let op = match name.as_str() {
                "hud_set" => decode_hud_set(rt, w, handles, &a2, &a3)?,
                "hud_remove" => HudOp::Remove(parse_hud_key(rt, &a2)?),
                "hud_clear" => HudOp::Clear,
                _ => unreachable!(),
            };
            hud_ops.push(op);
        }
        "mission_objective" => {
            if !handles.mission || !handles.hud {
                return Err(Fault::Value);
            }
            if hud_ops.len() >= mod_hud::MAX_BATCH_OPS {
                *detail = Some(format!(
                    "HUD commands exceeded limit of {} per batch",
                    mod_hud::MAX_BATCH_OPS
                ));
                return Err(Fault::Budget);
            }
            let id = parse_hud_key(rt, &a2)?;
            let status = parse_hud_status(rt, &a3)?;
            hud_ops.push(HudOp::MissionObjective { id, status });
        }
        "mission_transmit" => {
            if !handles.mission || !handles.hud {
                return Err(Fault::Value);
            }
            if hud_ops.len() >= mod_hud::MAX_BATCH_OPS {
                *detail = Some(format!(
                    "HUD commands exceeded limit of {} per batch",
                    mod_hud::MAX_BATCH_OPS
                ));
                return Err(Fault::Budget);
            }
            let id = parse_hud_key(rt, &a2)?;
            let ticks = parse_hud_u32(&a3, 1, mod_hud::MAX_TICKS)?;
            hud_ops.push(HudOp::MissionTransmit { id, ticks });
        }
        _ => return Err(Fault::Value),
    }
    Ok(())
}
