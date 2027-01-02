//! Read-only match inputs shared by gameplay and map generation. The hosts
//! supply validated scalars in canonical order and expose no raw table access.

use moonseed::{
    HostRegistry, LuaFault, MultiValue, NativeContext, NativePolicy, NativeReturn, Runtime, Table,
    Value,
};

/// A resolved option. IDs are copied into the guest as strings, without labels.
pub enum Scalar<'a> {
    /// Toggle.
    Bool(bool),
    /// Signed integer.
    Int(i32),
    /// Selected choice ID.
    Enum(&'a str),
}

const REJECT: &str = "reject_option_write"; // nocite: design: private VM symbol
const GUARD: &str = "guard_options_field"; // nocite: design: private VM symbol
const READ_ONLY: &str = "options are read-only"; // nocite: design: fixed diagnostic

fn reject(cx: &mut NativeContext<'_>) -> moonseed::Result<NativeReturn> {
    let message = cx.create_string(READ_ONLY)?;
    Ok(NativeReturn::Error(Value::String(message)))
}

/// Recover only the fixed write diagnostic. Moonseed's fault class alone
/// reports "error", and arbitrary guest messages must stay inside the VM.
pub fn write_error(rt: &mut Runtime, fault: LuaFault) -> Option<&'static str> {
    if fault != LuaFault::Error {
        return None;
    }
    let Value::String(message) = rt.main_error().ok().flatten()?.value else {
        return None;
    };
    (message.to_str(rt).ok()? == READ_ONLY).then_some(READ_ONLY)
}

/// Register private, VM-local metamethods for a run with nonempty options.
/// Neither closure is published as a global or has access to host state.
pub fn register(registry: &mut HostRegistry) {
    registry.function(REJECT, NativePolicy::VmLocal, reject);
    registry.function(GUARD, NativePolicy::VmLocal, |cx| {
        if cx.string_bytes(1) == Some(b"options") {
            return reject(cx);
        }
        // Keep ordinary writes to other game/map fields, including new keys.
        let (owner, key, value): (Table, Value, Value) = cx.arguments()?;
        cx.raw_set(&owner, key, value)?;
        Ok(NativeReturn::Return(MultiValue::new()))
    });
}

fn protect(rt: &mut Runtime, table: &Table, lookup: Table, guard: &str) -> moonseed::Result<()> {
    let meta = rt.create_table()?;
    let write = rt.make_closure(guard, ())?;
    meta.raw_set(rt, "__index", lookup)?;
    meta.raw_set(rt, "__newindex", write)?;
    meta.raw_set(rt, "__metatable", false)?;
    table.set_metatable(rt, Some(&meta))
}

/// Install on a fresh game/map table after [register]. Return the proxy so
/// gameplay can exclude it from persistent memory. An empty input leaves the
/// owner untouched and requires no registration or VM allocations.
pub fn install<'a>(
    rt: &mut Runtime,
    owner: &Table,
    entries: impl ExactSizeIterator<Item = (&'a str, Scalar<'a>)>,
) -> moonseed::Result<Option<Table>> {
    if entries.len() == 0 {
        return Ok(None);
    }
    let values = rt.create_table()?;
    for (key, value) in entries {
        match value {
            Scalar::Bool(b) => values.raw_set(rt, key, b)?,
            Scalar::Int(n) => values.raw_set(rt, key, n)?,
            Scalar::Enum(id) => values.raw_set(rt, key, id)?,
        }
    }
    // Lua bypasses __newindex for existing fields. Both the option keys
    // and the owner's "options" field must therefore live behind __index.
    let proxy = rt.create_table()?;
    protect(rt, &proxy, values, REJECT)?;
    let fields = rt.create_table()?;
    fields.raw_set(rt, "options", proxy.clone())?;
    protect(rt, owner, fields, GUARD)?;
    Ok(Some(proxy))
}
