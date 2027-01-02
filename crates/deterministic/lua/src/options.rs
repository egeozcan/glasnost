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

const REJECT_OPTIONS: &str = "reject_option_write"; // nocite: design: private VM symbol
const REJECT_MISSION: &str = "reject_mission_write"; // nocite: design #631 private VM symbol
const GUARD_OPTIONS: &str = "guard_options_field"; // nocite: design: private VM symbol
const GUARD_MISSION: &str = "guard_mission_field"; // nocite: design #631 private VM symbol
const GUARD_BOTH: &str = "guard_options_and_mission_fields"; // nocite: design #631 private VM symbol
const OPTIONS_READ_ONLY: &str = "options are read-only"; // nocite: design: fixed diagnostic
const MISSION_READ_ONLY: &str = "mission is read-only"; // nocite: design #631 fixed diagnostic

fn reject_with(cx: &mut NativeContext<'_>, msg: &str) -> moonseed::Result<NativeReturn> {
    let message = cx.create_string(msg)?;
    Ok(NativeReturn::Error(Value::String(message)))
}

fn reject_options(cx: &mut NativeContext<'_>) -> moonseed::Result<NativeReturn> {
    reject_with(cx, OPTIONS_READ_ONLY)
}

fn reject_mission(cx: &mut NativeContext<'_>) -> moonseed::Result<NativeReturn> {
    reject_with(cx, MISSION_READ_ONLY)
}

fn write_ordinary(cx: &mut NativeContext<'_>) -> moonseed::Result<NativeReturn> {
    // Keep ordinary writes to other game/map fields, including new keys.
    let (owner, key, value): (Table, Value, Value) = cx.arguments()?;
    cx.raw_set(&owner, key, value)?;
    Ok(NativeReturn::Return(MultiValue::new()))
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
    match message.to_str(rt).ok()? {
        OPTIONS_READ_ONLY => Some(OPTIONS_READ_ONLY),
        MISSION_READ_ONLY => Some(MISSION_READ_ONLY),
        _ => None,
    }
}

/// Register private, VM-local metamethods for read-only `options` and/or
/// `mission` fields. None of these closures is published as a global or has
/// access to host state.
pub fn register(registry: &mut HostRegistry) {
    registry.function(REJECT_OPTIONS, NativePolicy::VmLocal, reject_options);
    registry.function(REJECT_MISSION, NativePolicy::VmLocal, reject_mission);
    registry.function(GUARD_OPTIONS, NativePolicy::VmLocal, |cx| {
        if cx.string_bytes(1) == Some(b"options") {
            return reject_options(cx);
        }
        write_ordinary(cx)
    });
    registry.function(GUARD_MISSION, NativePolicy::VmLocal, |cx| {
        if cx.string_bytes(1) == Some(b"mission") {
            return reject_mission(cx);
        }
        write_ordinary(cx)
    });
    registry.function(GUARD_BOTH, NativePolicy::VmLocal, |cx| {
        match cx.string_bytes(1) {
            Some(b"options") => reject_options(cx),
            Some(b"mission") => reject_mission(cx),
            _ => write_ordinary(cx),
        }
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

/// Wrap `backing` in a fresh read-only proxy table that rejects writes with
/// `"mission is read-only"` and hides its metatable (`#631`).
pub fn protect_mission_table(rt: &mut Runtime, backing: Table) -> moonseed::Result<Table> {
    let proxy = rt.create_table()?;
    protect(rt, &proxy, backing, REJECT_MISSION)?;
    Ok(proxy)
}

/// Install read-only `options` and/or `mission` fields onto a fresh `game`/`map`
/// table using a single composed metatable after [`register`]. Returns
/// `(options_proxy, mission_proxy)` so gameplay can exclude them from persistent
/// memory. When both inputs are absent, `owner` is left untouched.
pub fn install_with_mission<'a>(
    rt: &mut Runtime,
    owner: &Table,
    entries: impl ExactSizeIterator<Item = (&'a str, Scalar<'a>)>,
    mission_backing: Option<Table>,
) -> moonseed::Result<(Option<Table>, Option<Table>)> {
    let has_options = entries.len() > 0;
    let has_mission = mission_backing.is_some();
    if !has_options && !has_mission {
        return Ok((None, None));
    }

    let fields = rt.create_table()?;

    let options_proxy = if has_options {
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
        protect(rt, &proxy, values, REJECT_OPTIONS)?;
        fields.raw_set(rt, "options", proxy.clone())?;
        Some(proxy)
    } else {
        None
    };

    let mission_proxy = if let Some(backing) = mission_backing {
        let proxy = protect_mission_table(rt, backing)?;
        fields.raw_set(rt, "mission", proxy.clone())?;
        Some(proxy)
    } else {
        None
    };

    let guard = match (has_options, has_mission) {
        (true, true) => GUARD_BOTH,
        (true, false) => GUARD_OPTIONS,
        (false, true) => GUARD_MISSION,
        (false, false) => unreachable!(),
    };
    protect(rt, owner, fields, guard)?;
    Ok((options_proxy, mission_proxy))
}

/// Install on a fresh game/map table after [register]. Return the proxy so
/// gameplay can exclude it from persistent memory. An empty input leaves the
/// owner untouched and requires no registration or VM allocations.
pub fn install<'a>(
    rt: &mut Runtime,
    owner: &Table,
    entries: impl ExactSizeIterator<Item = (&'a str, Scalar<'a>)>,
) -> moonseed::Result<Option<Table>> {
    install_with_mission(rt, owner, entries, None).map(|(opt, _)| opt)
}

#[cfg(test)]
mod tests {
    use super::*;
    use moonseed::{Config, Journal, StepOutcome};

    fn run_lua(
        source: &str,
        with_options: bool,
        with_mission: bool,
    ) -> Result<i64, Option<&'static str>> {
        let mut registry = HostRegistry::new();
        if with_options || with_mission {
            register(&mut registry);
        }
        let mut rt = Runtime::builder()
            .config(Config::default())
            .registry(registry)
            .build()
            .unwrap();
        let game = rt.create_table().unwrap();
        let opt_list = if with_options {
            vec![("speed", Scalar::Int(5)), ("mode", Scalar::Enum("hard"))]
        } else {
            vec![]
        };
        let mission_backing = if with_mission {
            let m = rt.create_table().unwrap();
            m.raw_set(&mut rt, "id", "bay").unwrap();
            let houses_backing = rt.create_table().unwrap();
            houses_backing.raw_set(&mut rt, "crew", 0).unwrap();
            let houses_proxy = protect_mission_table(&mut rt, houses_backing).unwrap();
            m.raw_set(&mut rt, "houses", houses_proxy).unwrap();
            Some(m)
        } else {
            None
        };
        let (op, mp) =
            install_with_mission(&mut rt, &game, opt_list.into_iter(), mission_backing).unwrap();
        assert_eq!(op.is_some(), with_options);
        assert_eq!(mp.is_some(), with_mission);
        rt.globals().raw_set(&mut rt, "game", game).unwrap();
        let chunk = crate::compile(source, b"=test").unwrap();
        rt.load_main(&chunk).unwrap();
        match rt.run(100_000, &mut Journal::new()).unwrap() {
            StepOutcome::Completed => Ok(rt.globals().raw_get(&mut rt, "res").unwrap_or(0)),
            StepOutcome::LuaError(fault) => Err(write_error(&mut rt, fault)),
            other => panic!("unexpected outcome: {other:?}"),
        }
    }

    #[test]
    fn options_and_mission_coexist_behind_one_composed_metatable() {
        let res = run_lua(
            "game.extra = 7; res = game.options.speed + game.mission.houses.crew + game.extra",
            true,
            true,
        )
        .unwrap();
        assert_eq!(res, 12);

        // Both fields are independently write-protected with distinct diagnostics.
        assert_eq!(
            run_lua("game.options = {}", true, true),
            Err(Some(OPTIONS_READ_ONLY))
        );
        assert_eq!(
            run_lua("game.options.speed = 9", true, true),
            Err(Some(OPTIONS_READ_ONLY))
        );
        assert_eq!(
            run_lua("game.mission = {}", true, true),
            Err(Some(MISSION_READ_ONLY))
        );
        assert_eq!(
            run_lua("game.mission.id = 'x'", true, true),
            Err(Some(MISSION_READ_ONLY))
        );
        assert_eq!(
            run_lua("game.mission.houses.crew = 3", true, true),
            Err(Some(MISSION_READ_ONLY))
        );

        // Mission-only mode protects mission while keeping game.options writable as an ordinary key.
        assert_eq!(
            run_lua("game.options = 4; res = game.options", false, true),
            Ok(4)
        );
        assert_eq!(
            run_lua("game.mission = 1", false, true),
            Err(Some(MISSION_READ_ONLY))
        );

        // Options-only mode preserves existing behavior while leaving game.mission ordinary.
        assert_eq!(
            run_lua("game.mission = 9; res = game.mission", true, false),
            Ok(9)
        );
        assert_eq!(
            run_lua("game.options = 1", true, false),
            Err(Some(OPTIONS_READ_ONLY))
        );
    }
}
