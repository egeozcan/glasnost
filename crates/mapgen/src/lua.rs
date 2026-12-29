//! A fresh Lua VM for one map. No libraries, host callbacks or retained state.

use std::sync::LazyLock;

use glasnost_lua::compile;
use glasnost_map::CellXY;
use moonseed::{
    CompiledChunk, Config, Journal, MemoryErrorPolicy, Runtime, StepOutcome, Table,
    TerminationReason, Value,
};

use crate::field::{Brush, Field, Material};
use crate::{Recipe, VERSION};

const FUEL: u64 = 8_000_000;
const OPERATIONS: i64 = 32_768;
const MEMORY: &str = "Lua memory limit exceeded";
static API: LazyLock<CompiledChunk> =
    LazyLock::new(|| compile(include_str!("api.lua"), b"=drawing").expect("checked map API"));

fn run(rt: &mut Runtime, chunk: &CompiledChunk) -> Result<(), String> {
    rt.load_main(chunk).map_err(|_| MEMORY)?;
    match rt.run(FUEL, &mut Journal::new()) {
        Ok(StepOutcome::Completed) => Ok(()),
        Ok(
            StepOutcome::Paused(_) | StepOutcome::Terminated(TerminationReason::FuelLimitExceeded),
        ) => Err("Lua instruction limit exceeded".into()),
        Ok(StepOutcome::Terminated(_)) => Err(MEMORY.into()),
        Ok(StepOutcome::LuaError(fault)) => {
            let line = rt
                .lua_traceback()
                .and_then(|b| std::str::from_utf8(b).ok())
                .and_then(|s| s.split_once("generator:"))
                .and_then(|(_, s)| s.split(':').next()?.parse::<u32>().ok());
            let reason = fault.text();
            Err(line.map_or_else(
                || format!("Lua: {reason}"),
                |n| format!("Lua line {n}: {reason}"),
            ))
        }
        _ => Err("Lua generator stopped unexpectedly".into()),
    }
}

fn install(rt: &mut Runtime, recipe: Recipe) -> moonseed::Result<Table> {
    let map = rt.create_table()?;
    map.raw_set(rt, "version", VERSION)?;
    map.raw_set(rt, "pack", recipe.pack.id())?;
    map.raw_set(rt, "seed", i64::from(recipe.seed))?;
    map.raw_set(rt, "players", recipe.players)?;
    map.raw_set(rt, "size", recipe.size)?;
    map.raw_set(rt, "radius", recipe.radius())?;
    let theater = glasnost_convert::map::to_vfs_theater(recipe.theater);
    map.raw_set(rt, "theater", theater.identifier().to_ascii_lowercase())?;
    let queue = rt.create_table()?;
    rt.globals().raw_set(rt, "map", map)?;
    rt.globals().raw_set(rt, "_drawing", queue.clone())?;
    Ok(queue)
}

fn script(source: &str) -> Result<CompiledChunk, String> {
    compile(source, b"=generator").map_err(|why| {
        why.chars()
            .filter(|c| !c.is_control())
            .take(160)
            .collect::<String>()
    })
}

/// Check a chosen script without running it or needing a mounted palette.
pub fn check_script(source: &str) -> Result<(), String> {
    script(source).map(drop)
}

pub(super) fn draw(recipe: Recipe, source: &str) -> Result<Field, String> {
    let chunk = script(source)?;
    let mut config = Config::default();
    config.fuel_limit = Some(FUEL);
    config.max_objects = 65_536;
    config.max_stack_slots = 4096;
    config.max_logical_heap = 32 * 1024 * 1024;
    config.max_string_bytes = 16 * 1024;
    let mut rt = Runtime::builder()
        .config(config)
        .memory_error_policy(MemoryErrorPolicy::Terminal)
        .build()
        .map_err(|_| MEMORY)?;
    let queue = install(&mut rt, recipe).map_err(|_| MEMORY)?;
    run(&mut rt, &API)?;
    run(&mut rt, &chunk)?;

    // The prelude alone owns the packed array. No guest code can run here.
    let count = queue.raw_len(&rt).map_err(|_| MEMORY)?;
    if count > OPERATIONS {
        return Err(format!("More than {OPERATIONS} map operations"));
    }
    let mut field = Field::new(recipe);
    if count == 0 {
        return Err("Begin with map.require_version(1)".into());
    }
    for i in 1..=count {
        let op: Table = queue.raw_get(&mut rt, i).map_err(|_| MEMORY)?;
        apply(&mut rt, &mut field, op, i == 1)
            .map_err(|why| format!("Map operation {i}: {why}"))?;
    }
    field.validate()?;
    Ok(field)
}

fn integer(value: Value) -> Result<i32, String> {
    match value {
        Value::Integer(n) => i32::try_from(n).map_err(|_| "integer out of range".into()),
        _ => Err("expected an integer".into()),
    }
}

fn apply(rt: &mut Runtime, field: &mut Field, op: Table, first: bool) -> Result<(), String> {
    let mut arg = |i: i32| op.raw_get::<_, Value>(rt, i).map_err(|_| MEMORY);
    let Value::String(kind) = arg(1)? else {
        return Err("invalid operation".into());
    };
    let [x, y, material, stage, x2, y2, width] = [
        arg(2)?,
        arg(3)?,
        arg(4)?,
        arg(5)?,
        arg(6)?,
        arg(7)?,
        arg(8)?,
    ];
    let kind = kind.to_str(rt).map_err(|_| MEMORY)?;
    if first {
        if kind != "version" {
            return Err("begin with map.require_version(1)".into());
        }
        if integer(x)? != VERSION {
            return Err(format!("unsupported API, use version {VERSION}"));
        }
        return Ok(());
    }
    match kind {
        "version" => return Err("declare the API version only once".into()),
        "bad_range" => return Err("invalid map.rand interval".into()),
        _ => {}
    }
    let radius = field.recipe.radius();
    let point = |x, y| {
        let p = CellXY::new(integer(x)?, integer(y)?);
        if !(-radius..=radius).contains(&p.x) || !(-radius..=radius).contains(&p.y) {
            return Err(format!("coordinates must be within -{radius} to {radius}"));
        }
        Ok(p)
    };
    let a = point(x, y)?;
    let brush = match kind {
        "start" => return field.start(a),
        "cell" => Brush::Cell,
        "disc" => Brush::Disc(integer(width)?),
        "rect" => Brush::Rect(point(x2, y2)?),
        "line" => Brush::Line(point(x2, y2)?, integer(width)?),
        _ => return Err("invalid brush".into()),
    };
    let Value::String(s) = material else {
        return Err("expected a material name".into());
    };
    let stage = match stage {
        Value::Nil => None,
        n => Some(integer(n)?),
    };
    let tile = Material::parse(s.to_str(rt).map_err(|_| "invalid material")?, stage)?;
    field.paint(a, brush, tile)
}
