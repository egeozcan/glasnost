//! A fresh Lua VM for one map. No libraries, external capabilities or retained state.

use std::sync::LazyLock;

use glasnost_lua::options::{self, Scalar};
use glasnost_lua::{Linked, SourceMap, compile};
use glasnost_map::CellXY;
use glasnost_sim::mod_options::{ModOptions, Value as OptionValue};
use moonseed::{
    CompiledChunk, Config, HostRegistry, Journal, MemoryErrorPolicy, Runtime, StepOutcome, Table,
    TerminationReason, Value,
};

use crate::field::{Brush, Field, Material, StructureRole};
use crate::{BiomeSlug, MAX_VERSION, Palette, Recipe, VERSION};

const FUEL: u64 = 8_000_000;
const OPERATIONS: i64 = 32_768;
const MAX_LOGS: usize = 32;
const MAX_LOG_BYTES: usize = 160;
const MEMORY: &str = "Lua memory limit exceeded";
static API: LazyLock<CompiledChunk> =
    LazyLock::new(|| compile(include_str!("api.lua"), b"=drawing").expect("checked map API"));

pub(super) enum Script<'a> {
    Plain(&'a str),
    Linked(&'a Linked),
}

fn run(rt: &mut Runtime, chunk: &CompiledChunk, lines: Option<&SourceMap>) -> Result<(), String> {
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
            if let Some(lines) = lines {
                return Err(match line.and_then(|n| lines.location(n)) {
                    Some(location) => format!("Lua runtime error at {location}"),
                    None => "Lua runtime error in linked generator".into(),
                });
            }
            let reason = options::write_error(rt, fault).unwrap_or_else(|| fault.text());
            Err(line.map_or_else(
                || format!("Lua: {reason}"),
                |n| format!("Lua line {n}: {reason}"),
            ))
        }
        _ => Err("Lua generator stopped unexpectedly".into()),
    }
}

fn install(
    rt: &mut Runtime,
    recipe: Recipe,
    palette: Option<&Palette>,
) -> moonseed::Result<(Table, Table)> {
    let map = rt.create_table()?;
    map.raw_set(rt, "version", VERSION)?;
    map.raw_set(rt, "max_version", MAX_VERSION)?;
    map.raw_set(rt, "pack", recipe.pack.id())?;
    map.raw_set(rt, "seed", i64::from(recipe.seed))?;
    map.raw_set(rt, "players", recipe.players)?;
    map.raw_set(rt, "size", recipe.size)?;
    map.raw_set(rt, "radius", recipe.radius())?;
    let theater = glasnost_convert::map::to_vfs_theater(recipe.theater);
    map.raw_set(rt, "theater", theater.identifier().to_ascii_lowercase())?;
    let caps = rt.create_table()?;
    let structures = rt.create_table()?;
    if let Some(p) = palette {
        caps.raw_set(rt, "trees", !p.trees.is_empty())?;
        for role in ["oil", "hospital", "airport", "bunker", "tech"] {
            structures.raw_set(rt, role, p.structure_id(role).is_some())?;
        }
    } else {
        caps.raw_set(rt, "trees", false)?;
    }
    caps.raw_set(rt, "structures", structures)?;
    let queue = rt.create_table()?;
    let logs = rt.create_table()?;
    rt.globals().raw_set(rt, "map", map)?;
    rt.globals().raw_set(rt, "_drawing", queue.clone())?;
    rt.globals().raw_set(rt, "_logs", logs.clone())?;
    rt.globals().raw_set(rt, "_caps", caps)?;
    Ok((queue, logs))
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

#[cfg(test)]
pub(super) fn draw(recipe: Recipe, source: &str) -> Result<Field, String> {
    draw_inner(
        recipe,
        Script::Plain(source),
        None,
        true,
        &ModOptions::default(),
    )
    .map(|(field, _, _)| field)
}

pub(super) fn draw_with_metadata(
    recipe: Recipe,
    source: Script<'_>,
    palette: &Palette,
    allow_biome_call: bool,
    options: &ModOptions,
) -> Result<(Field, Vec<String>, Option<BiomeSlug>), String> {
    draw_inner(recipe, source, Some(palette), allow_biome_call, options)
}

fn draw_inner(
    recipe: Recipe,
    source: Script<'_>,
    palette: Option<&Palette>,
    allow_biome_call: bool,
    options: &ModOptions,
) -> Result<(Field, Vec<String>, Option<BiomeSlug>), String> {
    let plain;
    let (chunk, lines) = match source {
        Script::Plain(text) => {
            plain = script(text)?;
            (&plain, None)
        }
        Script::Linked(linked) => (linked.chunk.as_ref(), Some(&linked.lines)),
    };
    let mut config = Config::default();
    config.fuel_limit = Some(FUEL);
    config.max_objects = 65_536;
    config.max_stack_slots = 4096;
    config.max_logical_heap = 32 * 1024 * 1024;
    config.max_string_bytes = 16 * 1024;
    let mut registry = HostRegistry::new();
    if !options.is_empty() {
        options::register(&mut registry);
    }
    let mut rt = Runtime::builder()
        .config(config)
        .registry(registry)
        .memory_error_policy(MemoryErrorPolicy::Terminal)
        .build()
        .map_err(|_| MEMORY)?;
    let (queue, logs_table) = install(&mut rt, recipe, palette).map_err(|_| MEMORY)?;
    run(&mut rt, &API, None)?;
    if !options.is_empty() {
        let map: Table = rt.globals().raw_get(&mut rt, "map").map_err(|_| MEMORY)?;
        let entries = options.as_slice().iter().map(|entry| {
            let value = match &entry.value {
                OptionValue::Bool(b) => Scalar::Bool(*b),
                OptionValue::Int(n) => Scalar::Int(*n),
                OptionValue::Enum(id) => Scalar::Enum(id),
            };
            (entry.key.as_str(), value)
        });
        options::install(&mut rt, &map, entries).map_err(|_| MEMORY)?;
    }
    run(&mut rt, chunk, lines)?;

    // The prelude alone owns the packed array. No guest code can run here.
    let count = queue.raw_len(&rt).map_err(|_| MEMORY)?;
    if count > OPERATIONS {
        return Err(format!("More than {OPERATIONS} map operations"));
    }
    let ramp_mask = palette.map_or(u16::MAX, Palette::ramp_mask);
    let mut field = Field::new(recipe, ramp_mask);
    let mut biome = None;
    if count == 0 {
        return Err("Begin with map.require_version(1) or map.require_version(2)".into());
    }
    for i in 1..=count {
        let op: Table = queue.raw_get(&mut rt, i).map_err(|_| MEMORY)?;
        apply(
            &mut rt,
            &mut field,
            &mut biome,
            palette,
            op,
            i == 1,
            allow_biome_call,
        )
        .map_err(|why| format!("Map operation {i}: {why}"))?;
    }
    field.validate()?;
    let logs = read_logs(&mut rt, &logs_table);
    Ok((field, logs, biome))
}

fn read_logs(rt: &mut Runtime, logs: &Table) -> Vec<String> {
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
                Ok(text) => text
                    .bytes()
                    .filter(|b| (0x20..=0x7E).contains(b))
                    .take(MAX_LOG_BYTES)
                    .map(char::from)
                    .collect(),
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

fn integer(value: Value) -> Result<i32, String> {
    match value {
        Value::Integer(n) => i32::try_from(n).map_err(|_| "integer out of range".into()),
        _ => Err("expected an integer".into()),
    }
}

fn apply(
    rt: &mut Runtime,
    field: &mut Field,
    biome: &mut Option<BiomeSlug>,
    palette: Option<&Palette>,
    op: Table,
    first: bool,
    allow_biome_call: bool,
) -> Result<(), String> {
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
            return Err("begin with map.require_version(1) or map.require_version(2)".into());
        }
        let version = integer(x)?;
        if !(VERSION..=MAX_VERSION).contains(&version) {
            return Err(format!(
                "unsupported API, use version {VERSION} or {MAX_VERSION}"
            ));
        }
        field.api_version = version;
        return Ok(());
    }
    match kind {
        "version" => return Err("declare the API version only once".into()),
        "bad_range" => return Err("invalid map.rand interval".into()),
        "biome" => {
            if !allow_biome_call {
                return Err(
                    "map.biome() is not allowed in packaged mod generators; bind biomes via tilesets.json generator_bindings in a client-only cosmetic package"
                        .into(),
                );
            }
            let Value::String(slug_val) = x else {
                return Err("map.biome() expects a biome slug string".into());
            };
            let slug_str = slug_val.to_str(rt).map_err(|_| "invalid biome slug")?;
            *biome = Some(BiomeSlug::parse(slug_str)?);
            return Ok(());
        }
        _ => {}
    }
    if matches!(kind, "elevate" | "elevate_rect" | "tree" | "structure") && field.api_version < 2 {
        return Err(format!("{kind} requires map.require_version(2)"));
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
    match kind {
        "start" => return field.start(a),
        "elevate" => {
            return field.elevate(a, Brush::Disc(integer(width)?), integer(material)?);
        }
        "elevate_rect" => {
            return field.elevate(a, Brush::Rect(point(x2, y2)?), integer(material)?);
        }
        "tree" => {
            let variant = match material {
                Value::Nil => 1,
                v => integer(v)?,
            };
            let available = palette.is_none_or(|p| !p.trees.is_empty());
            return field.tree(a, variant, available);
        }
        "structure" => {
            let Value::String(role) = material else {
                return Err("expected a structure role name".into());
            };
            let role_str = role.to_str(rt).map_err(|_| "invalid structure role")?;
            let role = StructureRole::parse(role_str)?;
            let asset = palette.and_then(|p| p.structure_asset(role.as_str()));
            return field.structure(a, role, asset);
        }
        _ => {}
    }
    let brush = match kind {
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
