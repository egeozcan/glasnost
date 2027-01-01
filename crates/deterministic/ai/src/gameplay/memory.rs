//! Bounded nested persistent memory for Gameplay Lua scripts.
//!
//! Wire-compatible with v1 flat `BTreeMap<String, Scalar>`: `MemValue` preserves
//! postcard variant indices `0 = Int`, `1 = Bool`, `2 = Text` and appends
//! `3 = Table`, so flat scalar memory encodes to the exact same bytes as v1.
//!
//! Deserialization enforces hard depth, total-key, string-length, and byte-weight
//! budgets mid-stream (never unbounded recursive `#[derive(Deserialize)]`), so
//! untrusted saves cannot stack-overflow or allocate unbounded memory.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use moonseed::{Runtime, Table, Value};
use serde::de::{self, DeserializeSeed, Deserializer, MapAccess, Visitor};
use serde::{Deserialize, Serialize};

use crate::lua_host::VmFault;

/// Maximum nested table depth (`memory` itself is depth 0; nested tables allowed at depths `1..=4`).
pub const MAX_MEMORY_DEPTH: usize = 4; // nocite: design: bounded gameplay nested memory depth
/// Maximum total key-value entries across the entire `memory` tree (v2).
pub const MAX_MEMORY_KEYS: usize = 256; // nocite: design: bounded gameplay nested memory keys
/// Maximum top-level key-value entries in legacy v1 flat scalar memory.
pub const MAX_V1_MEMORY_KEYS: usize = 64; // nocite: design: legacy v1 flat memory key cap
/// Maximum UTF-8 byte length of any string key or string value.
pub const MAX_STRING_BYTES: usize = 128; // nocite: design: bounded gameplay memory string length
/// Maximum deterministic byte-weight of a v2 script's memory tree.
const MAX_V2_MEMORY_BYTES: usize = 16 * 1024; // nocite: design: v2 persistent memory budget
/// Decode before the program version is known, allowing the largest legal
/// flat v1 map. State validation then enforces the program's own limits.
// nocite: design: each v1 entry has at most two full-length strings
const MAX_V1_MEMORY_BYTES: usize =
    MAX_V1_MEMORY_KEYS * 2 * (MAX_STRING_BYTES + WEIGHT_TEXT_OVERHEAD);

// nocite: design: deterministic byte-weight accounting constants for memory budget
const WEIGHT_INT: usize = 8;
const WEIGHT_BOOL: usize = 1; // nocite: design: bool byte weight
const WEIGHT_TEXT_OVERHEAD: usize = 8; // nocite: design: string header byte weight
const WEIGHT_TABLE_OVERHEAD: usize = 16; // nocite: design: nested table header byte weight

/// Key inside a nested gameplay memory table (integer or short UTF-8 string).
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
pub enum MemKey {
    /// 64-bit signed integer key (e.g. array index or house/unit ID).
    Int(i64),
    /// Short UTF-8 string key (`<= MAX_STRING_BYTES`).
    Text(String),
}

/// Persistent value inside gameplay `memory`.
/// Variant order `0=Int, 1=Bool, 2=Text` MUST stay identical to `lua_host::Scalar`
/// for wire compatibility with v1 flat gameplay saves and golden hashes.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum MemValue {
    /// 64-bit signed integer.
    Int(i64),
    /// Boolean flag.
    Bool(bool),
    /// Short UTF-8 string (`<= MAX_STRING_BYTES`).
    Text(String),
    /// Bounded nested table (depth `1..=MAX_MEMORY_DEPTH`).
    Table(BTreeMap<MemKey, MemValue>),
}

/// Top-level persistent gameplay memory (`BTreeMap<String, MemValue>`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameplayMemory(pub BTreeMap<String, MemValue>);

impl GameplayMemory {
    /// Empty persistent memory.
    pub fn new() -> Self {
        Self(BTreeMap::new())
    }

    /// Whether no top-level keys are stored.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

impl Serialize for GameplayMemory {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        self.0.serialize(serializer)
    }
}

struct Budget {
    byte_limit: usize,
    keys: usize,
    bytes: usize,
}

impl Budget {
    fn new(byte_limit: usize) -> Self {
        Self {
            byte_limit,
            keys: 0,
            bytes: 0,
        }
    }

    fn add_entry_key_str(&mut self, s: &str) -> Result<(), ()> {
        if s.len() > MAX_STRING_BYTES {
            return Err(());
        }
        self.keys = self.keys.checked_add(1).ok_or(())?;
        if self.keys > MAX_MEMORY_KEYS {
            return Err(());
        }
        self.add_bytes(WEIGHT_TEXT_OVERHEAD + s.len())
    }

    fn add_entry_key(&mut self, k: &MemKey) -> Result<(), ()> {
        self.keys = self.keys.checked_add(1).ok_or(())?;
        if self.keys > MAX_MEMORY_KEYS {
            return Err(());
        }
        match k {
            MemKey::Int(_) => self.add_bytes(WEIGHT_INT),
            MemKey::Text(s) => {
                if s.len() > MAX_STRING_BYTES {
                    return Err(());
                }
                self.add_bytes(WEIGHT_TEXT_OVERHEAD + s.len())
            }
        }
    }

    fn add_bytes(&mut self, n: usize) -> Result<(), ()> {
        self.bytes = self.bytes.checked_add(n).ok_or(())?;
        if self.bytes > self.byte_limit {
            return Err(());
        }
        Ok(())
    }
}

/// Validate all depth, key-count, string-length, and byte-weight bounds.
pub fn valid_v2_memory(mem: &GameplayMemory) -> bool {
    let mut b = Budget::new(MAX_V2_MEMORY_BYTES);
    for (k, v) in &mem.0 {
        if b.add_entry_key_str(k).is_err() || check_value(v, 0, &mut b).is_err() {
            return false;
        }
    }
    true
}

fn check_value(v: &MemValue, depth: usize, b: &mut Budget) -> Result<(), ()> {
    match v {
        MemValue::Int(_) => b.add_bytes(WEIGHT_INT),
        MemValue::Bool(_) => b.add_bytes(WEIGHT_BOOL),
        MemValue::Text(s) => {
            if s.len() > MAX_STRING_BYTES {
                return Err(());
            }
            b.add_bytes(WEIGHT_TEXT_OVERHEAD + s.len())
        }
        MemValue::Table(map) => {
            let next = depth + 1;
            if next > MAX_MEMORY_DEPTH {
                return Err(());
            }
            b.add_bytes(WEIGHT_TABLE_OVERHEAD)?;
            for (k, val) in map {
                b.add_entry_key(k)?;
                check_value(val, next, b)?;
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// Custom depth/key/weight-bounded Deserialize (safe against untrusted saves)

struct BoundedMemKey;

impl<'de> DeserializeSeed<'de> for BoundedMemKey {
    type Value = MemKey;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct KeyVisitor;
        impl<'de> Visitor<'de> for KeyVisitor {
            type Value = MemKey;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a MemKey enum")
            }

            fn visit_enum<A: de::EnumAccess<'de>>(self, data: A) -> Result<Self::Value, A::Error> {
                use de::VariantAccess;
                let (tag, variant): (u32, _) = data.variant()?;
                match tag {
                    0 => Ok(MemKey::Int(variant.newtype_variant()?)),
                    1 => {
                        let s: String = variant.newtype_variant()?;
                        if s.len() > MAX_STRING_BYTES {
                            return Err(de::Error::custom("memory key exceeds string limit"));
                        }
                        Ok(MemKey::Text(s))
                    }
                    _ => Err(de::Error::custom("invalid MemKey variant")),
                }
            }
        }
        deserializer.deserialize_enum("MemKey", &["Int", "Text"], KeyVisitor)
    }
}

struct BoundedMemValue<'a> {
    depth: usize,
    budget: &'a mut Budget,
}

impl<'de> DeserializeSeed<'de> for BoundedMemValue<'_> {
    type Value = MemValue;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct ValVisitor<'a> {
            depth: usize,
            budget: &'a mut Budget,
        }
        impl<'de> Visitor<'de> for ValVisitor<'_> {
            type Value = MemValue;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a MemValue enum")
            }

            fn visit_enum<A: de::EnumAccess<'de>>(self, data: A) -> Result<Self::Value, A::Error> {
                use de::VariantAccess;
                let (tag, variant): (u32, _) = data.variant()?;
                match tag {
                    0 => {
                        self.budget
                            .add_bytes(WEIGHT_INT)
                            .map_err(|_| de::Error::custom("memory budget exceeded"))?;
                        Ok(MemValue::Int(variant.newtype_variant()?))
                    }
                    1 => {
                        self.budget
                            .add_bytes(WEIGHT_BOOL)
                            .map_err(|_| de::Error::custom("memory budget exceeded"))?;
                        Ok(MemValue::Bool(variant.newtype_variant()?))
                    }
                    // nocite: design: MemValue::Text variant index 2
                    2 => {
                        let s: String = variant.newtype_variant()?;
                        if s.len() > MAX_STRING_BYTES {
                            return Err(de::Error::custom("memory string exceeds limit"));
                        }
                        self.budget
                            .add_bytes(WEIGHT_TEXT_OVERHEAD + s.len())
                            .map_err(|_| de::Error::custom("memory budget exceeded"))?;
                        Ok(MemValue::Text(s))
                    }
                    // nocite: design: MemValue::Table variant index 3
                    3 => {
                        let next = self.depth + 1;
                        if next > MAX_MEMORY_DEPTH {
                            return Err(de::Error::custom("memory nesting depth exceeded"));
                        }
                        self.budget
                            .add_bytes(WEIGHT_TABLE_OVERHEAD)
                            .map_err(|_| de::Error::custom("memory budget exceeded"))?;
                        let map = variant.newtype_variant_seed(BoundedTableMap {
                            depth: next,
                            budget: self.budget,
                        })?;
                        Ok(MemValue::Table(map))
                    }
                    _ => Err(de::Error::custom("invalid MemValue variant")),
                }
            }
        }
        deserializer.deserialize_enum(
            "MemValue",
            &["Int", "Bool", "Text", "Table"],
            ValVisitor {
                depth: self.depth,
                budget: self.budget,
            },
        )
    }
}

struct BoundedTableMap<'a> {
    depth: usize,
    budget: &'a mut Budget,
}

impl<'de> DeserializeSeed<'de> for BoundedTableMap<'_> {
    type Value = BTreeMap<MemKey, MemValue>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        struct MapVisitor<'a> {
            depth: usize,
            budget: &'a mut Budget,
        }
        impl<'de> Visitor<'de> for MapVisitor<'_> {
            type Value = BTreeMap<MemKey, MemValue>;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a bounded memory table map")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut map = BTreeMap::new();
                while let Some(key) = access.next_key_seed(BoundedMemKey)? {
                    self.budget
                        .add_entry_key(&key)
                        .map_err(|_| de::Error::custom("memory key budget exceeded"))?;
                    let val = access.next_value_seed(BoundedMemValue {
                        depth: self.depth,
                        budget: self.budget,
                    })?;
                    if map.insert(key, val).is_some() {
                        return Err(de::Error::custom("duplicate memory key"));
                    }
                }
                Ok(map)
            }
        }
        deserializer.deserialize_map(MapVisitor {
            depth: self.depth,
            budget: self.budget,
        })
    }
}

impl<'de> Deserialize<'de> for GameplayMemory {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct RootVisitor;
        impl<'de> Visitor<'de> for RootVisitor {
            type Value = GameplayMemory;

            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a bounded gameplay memory map")
            }

            fn visit_map<A: MapAccess<'de>>(self, mut access: A) -> Result<Self::Value, A::Error> {
                let mut budget = Budget::new(MAX_V1_MEMORY_BYTES);
                let mut map = BTreeMap::new();
                while let Some(key) = access.next_key::<String>()? {
                    budget
                        .add_entry_key_str(&key)
                        .map_err(|_| de::Error::custom("memory key budget exceeded"))?;
                    let val = access.next_value_seed(BoundedMemValue {
                        depth: 0,
                        budget: &mut budget,
                    })?;
                    if map.insert(key, val).is_some() {
                        return Err(de::Error::custom("duplicate memory key"));
                    }
                }
                Ok(GameplayMemory(map))
            }
        }
        deserializer.deserialize_map(RootVisitor)
    }
}

// ---------------------------------------------------------------------------
// Lua VM <-> GameplayMemory conversion

/// Populate a fresh `memory` table inside `rt` from persisted `GameplayMemory`.
pub fn install_memory(rt: &mut Runtime, memory: &GameplayMemory) -> Result<Table, VmFault> {
    let state = rt.create_table()?;
    for (k, v) in &memory.0 {
        let lv = value_to_lua(rt, v)?;
        state.raw_set(rt, k.as_str(), lv)?;
    }
    Ok(state)
}

fn value_to_lua(rt: &mut Runtime, v: &MemValue) -> Result<Value, VmFault> {
    Ok(match v {
        MemValue::Int(n) => Value::Integer(*n),
        MemValue::Bool(b) => Value::Boolean(*b),
        MemValue::Text(s) => Value::String(rt.create_string(s.as_str())?),
        MemValue::Table(map) => {
            let t = rt.create_table()?;
            for (k, child) in map {
                let lv = value_to_lua(rt, child)?;
                match k {
                    MemKey::Int(n) => t.raw_set(rt, *n, lv)?,
                    MemKey::Text(s) => t.raw_set(rt, s.as_str(), lv)?,
                }
            }
            Value::Table(t)
        }
    })
}

/// Validate that `memory` satisfies legacy v1 flat scalar memory bounds
/// (at most 64 top-level string keys, scalar values only, `<= MAX_STRING_BYTES`).
pub fn valid_v1_memory(memory: &GameplayMemory) -> bool {
    memory.0.len() <= MAX_V1_MEMORY_KEYS
        && memory.0.iter().all(|(k, v)| {
            k.len() <= MAX_STRING_BYTES
                && !matches!(v, MemValue::Table(_))
                && !matches!(v, MemValue::Text(s) if s.len() > MAX_STRING_BYTES)
        })
}

/// Read back the `memory` table after script execution, enforcing depth, key,
/// string, byte-weight, forbidden-handle, and cycle/alias-DAG invariants.
/// When `v2` is `false`, enforces legacy v1 flat scalar memory bounds.
pub fn read_memory(
    rt: &mut Runtime,
    state: &Table,
    forbidden: &BTreeSet<moonseed::ObjectId>,
    v2: bool,
) -> Result<GameplayMemory, VmFault> {
    let mut visited = BTreeSet::new();
    visited.insert(state.id());
    let mut budget = Budget::new(if v2 {
        MAX_V2_MEMORY_BYTES
    } else {
        MAX_V1_MEMORY_BYTES
    });
    let mut map = BTreeMap::new();
    let mut prev = None;
    while let Some((key, value)) = state.next(rt, prev.as_ref())? {
        if !v2 && map.len() >= MAX_V1_MEMORY_KEYS {
            return Err(VmFault::State);
        }
        let Value::String(ks) = &key else {
            return Err(VmFault::State);
        };
        let kstr = ks.to_str(rt).map_err(|_| VmFault::State)?.to_owned();
        budget
            .add_entry_key_str(&kstr)
            .map_err(|_| VmFault::State)?;
        let mv = read_value(rt, &value, 0, &mut budget, &mut visited, forbidden, v2)?;
        map.insert(kstr, mv);
        prev = Some(key);
    }
    Ok(GameplayMemory(map))
}

fn read_value(
    rt: &mut Runtime,
    value: &Value,
    depth: usize,
    budget: &mut Budget,
    visited: &mut BTreeSet<moonseed::ObjectId>,
    forbidden: &BTreeSet<moonseed::ObjectId>,
    v2: bool,
) -> Result<MemValue, VmFault> {
    match value {
        Value::Integer(n) => {
            budget.add_bytes(WEIGHT_INT).map_err(|_| VmFault::State)?;
            Ok(MemValue::Int(*n))
        }
        Value::Boolean(b) => {
            budget.add_bytes(WEIGHT_BOOL).map_err(|_| VmFault::State)?;
            Ok(MemValue::Bool(*b))
        }
        Value::String(s) => {
            let text = s.to_str(rt).map_err(|_| VmFault::State)?;
            if text.len() > MAX_STRING_BYTES {
                return Err(VmFault::State);
            }
            budget
                .add_bytes(WEIGHT_TEXT_OVERHEAD + text.len())
                .map_err(|_| VmFault::State)?;
            Ok(MemValue::Text(text.to_owned()))
        }
        Value::Table(t) => {
            if !v2 {
                return Err(VmFault::State);
            }
            let next = depth + 1;
            if next > MAX_MEMORY_DEPTH {
                return Err(VmFault::State);
            }
            // Reject host capability handles (units, buildings, pending tokens).
            if forbidden.contains(&t.id()) {
                return Err(VmFault::State);
            }
            // Reject both cycles and aliased shared-reference DAGs so serialized
            // state size cannot explode exponentially.
            if !visited.insert(t.id()) {
                return Err(VmFault::State);
            }
            budget
                .add_bytes(WEIGHT_TABLE_OVERHEAD)
                .map_err(|_| VmFault::State)?;
            let mut map = BTreeMap::new();
            let mut prev = None;
            while let Some((k, v)) = t.next(rt, prev.as_ref())? {
                let mk = match &k {
                    Value::Integer(n) => MemKey::Int(*n),
                    Value::String(s) => {
                        let text = s.to_str(rt).map_err(|_| VmFault::State)?;
                        if text.len() > MAX_STRING_BYTES {
                            return Err(VmFault::State);
                        }
                        MemKey::Text(text.to_owned())
                    }
                    _ => return Err(VmFault::State),
                };
                budget.add_entry_key(&mk).map_err(|_| VmFault::State)?;
                let mv = read_value(rt, &v, next, budget, visited, forbidden, v2)?;
                map.insert(mk, mv);
                prev = Some(k);
            }
            Ok(MemValue::Table(map))
        }
        _ => Err(VmFault::State),
    }
}
