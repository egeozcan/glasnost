//! One local, explicit content selection. Only declared members reach their
//! respective hosts. The install's search path never sees the ZIP.

mod archive;
mod layout;

use std::sync::Arc;

use glasnost_ai::{gameplay, lua::Program};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::value::RawValue;

use super::{RuleFiles, install::LocalMap};
use crate::art;
pub use crate::art::Bundle as PackageArt;
use archive::Files;
pub use archive::MAX_BYTES;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    name: String,
    #[serde(default)]
    rules: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    ai: Option<String>,
    #[serde(default)]
    scripts: Vec<Box<RawValue>>,
    #[serde(default)]
    generators: Vec<Box<RawValue>>,
    #[serde(default)]
    maps: Vec<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    art: Option<String>,
}

// Optional fields can be omitted. An explicit null is never valid.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Script {
    file: String,
    #[serde(default)]
    events: Vec<String>,
    #[serde(default, deserialize_with = "present")]
    every: Option<u32>,
    #[serde(default)]
    units: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Named {
    name: String,
    file: String,
}

pub(super) struct Design {
    pub name: String,
    pub source: String,
}

/// The match loader receives just the shared rules and renderer inputs.
pub(crate) struct Content<'a> {
    pub rules: &'a RuleFiles,
    pub art: Option<&'a PackageArt>,
}

/// A checked, immutable snapshot. No VM, handles or host file names.
pub struct ModPackage {
    /// Original validated bytes, never reopened by path when sharing.
    pub(super) archive: Arc<[u8]>,
    name: String,
    pub(super) summary: String,
    pub(super) rules: RuleFiles,
    pub(super) ai: Option<Program>,
    pub(super) scripts: Vec<gameplay::Program>,
    pub(super) generators: Arc<[Design]>,
    pub(super) maps: Arc<[LocalMap]>,
    pub(super) art: Option<Arc<art::Bundle>>,
}

impl std::fmt::Debug for ModPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModPackage")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

fn label(name: &str, max: usize) -> Result<(), String> {
    if name.is_empty()
        || name.trim() != name
        || name.len() > max
        || !name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b" _-.'()".contains(&c))
    {
        return Err(format!(
            "Use a name of 1-{max} letters, digits, spaces or simple punctuation"
        ));
    }
    Ok(())
}

// A derived struct also accepts a positional JSON array. Require an object
// at both levels, retaining duplicate-field detection and source order.
fn object<T: DeserializeOwned>(bytes: &[u8]) -> Result<T, String> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a JSON object".into());
    }
    serde_json::from_slice(bytes).map_err(|e| {
        // Avoid printing arbitrary values or paths supplied in the JSON.
        let detail = e.to_string();
        let reason = if detail.starts_with("duplicate field") {
            "duplicate field"
        } else if detail.starts_with("missing field") {
            "missing required field"
        } else if detail.starts_with("unknown field") {
            "unknown field"
        } else if e.is_data() {
            "wrong field type"
        } else {
            "invalid JSON"
        };
        format!("line {}, column {}: {reason}", e.line(), e.column())
    })
}

fn named(raw: Vec<Box<RawValue>>, role: &str) -> Result<Vec<Named>, String> {
    if raw.len() > 16 {
        return Err(format!("Use at most 16 {role}s"));
    }
    let mut entries: Vec<Named> = Vec::new();
    for (i, value) in raw.iter().enumerate() {
        let entry: Named = object(value.get().as_bytes())
            .map_err(|why| format!("mod.json {role} {}: {why}", i + 1))?;
        label(&entry.name, 24).map_err(|why| format!("{role} {}: {why}", i + 1))?;
        if entries
            .iter()
            .any(|e| e.name.eq_ignore_ascii_case(&entry.name))
        {
            return Err(format!("Duplicate {role} name: {}", entry.name));
        }
        entries.push(entry);
    }
    Ok(entries)
}

fn text(files: &mut Files, path: &str, extension: &str) -> Result<String, String> {
    String::from_utf8(files.take(path, extension)?).map_err(|_| format!("Expected UTF-8: {path}"))
}

/// Keep the menu diagnostic short and single-line even for parser errors.
pub(super) fn diagnostic(message: &str) -> String {
    const LIMIT: usize = 200;

    // A package layer already identifies the rules. Leave room for its
    // filename and line number on the first line of a compact menu.
    let message = message
        .strip_prefix("the rules did not resolve: ")
        .filter(|s| s.starts_with("Rules "))
        .unwrap_or(message);

    // An ID can occur on either side of the final separator. Preserve
    // both ends of each part so a long name cannot push a trailing
    // explanation ("is already registered") out of the message.
    fn append(out: &mut String, text: &str, budget: usize, tail: usize) {
        if text.len() <= budget {
            out.push_str(text);
        } else {
            out.push_str(&text[..text.floor_char_boundary(budget - tail - 3)]);
            out.push_str("...");
            out.push_str(&text[text.ceil_char_boundary(text.len() - tail)..]);
        }
    }

    let mut result = String::new();
    let mut body = message;
    if message.len() > LIMIT
        && let Some((location, reason)) = message.rsplit_once(": ")
    {
        // Prefer the start of the location with the file, line and column.
        append(&mut result, location, LIMIT / 2 - 2, 20);
        result.push_str(": ");
        body = reason;
    }
    let remaining = LIMIT - result.len();
    append(&mut result, body, remaining, remaining / 2);
    result.retain(|c| !c.is_control());
    result
}

/// Only the bounded layout grammar is allowed for shared generator results.
pub(super) fn shared_layout(bytes: Vec<u8>) -> Result<LocalMap, String> {
    let mut map = layout::Budget::default().map("Generated", bytes)?;
    map.entry.label = "Generated map".into();
    Ok(map)
}

impl ModPackage {
    /// Name displayed on the main menu.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Read the chosen file once, including a streaming limit if it grows.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read(path: &std::path::Path) -> Result<Self, String> {
        use std::{fs, io::Read};

        let io = |_| "Cannot read the selected mod ZIP";
        let info = fs::metadata(path).map_err(io)?;
        if !info.is_file() {
            return Err("Choose a regular ZIP file".into());
        }
        if info.len() > MAX_BYTES as u64 {
            return Err("Choose a ZIP no larger than 64 MiB".into());
        }
        let mut bytes = Vec::new();
        fs::File::open(path)
            .map_err(io)?
            .take(MAX_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        Self::parse(&bytes)
    }

    /// Validate the complete archive and compile scripts without running them.
    /// Rules and media resolve later against the actual install and map.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        Files::read(bytes)
            .and_then(|files| Self::load(files, bytes))
            .map_err(|e| diagnostic(&e))
    }

    fn load(mut files: Files, bytes: &[u8]) -> Result<Self, String> {
        let manifest = files
            .take("mod.json", ".json")
            .map_err(|_| "Put mod.json at the root of the ZIP")?;
        let m: Manifest = object(&manifest).map_err(|why| format!("mod.json: {why}"))?;
        if m.schema != 1 {
            return Err("mod.json: expected schema 1".into());
        }
        label(&m.name, 32).map_err(|why| format!("mod.json: {why}"))?;
        if m.rules.is_empty()
            && m.ai.is_none()
            && m.scripts.is_empty()
            && m.generators.is_empty()
            && m.maps.is_empty()
            && m.art.is_none()
        {
            return Err("mod.json: declare rules, ai, scripts, generators, maps or art".into());
        }
        let mut rules = RuleFiles::default();
        for (i, path) in m.rules.iter().enumerate() {
            let source = text(&mut files, path, ".jsonc")
                .map_err(|why| format!("Rules {}: {why}", i + 1))?;
            let base = path.rsplit('/').next().unwrap_or(path);
            rules.push(&format!("Rules {} {base}", i + 1), source)?;
        }
        let ai =
            m.ai.map(|path| {
                let source = text(&mut files, &path, ".lua").map_err(|why| format!("AI: {why}"))?;
                Program::compile(&source).map_err(|why| format!("AI: {why}"))
            })
            .transpose()?;
        if m.scripts.len() > gameplay::MAX_SCRIPTS {
            return Err(format!(
                "Use at most {} gameplay scripts",
                gameplay::MAX_SCRIPTS
            ));
        }
        let mut scripts = Vec::new();
        for (i, value) in m.scripts.iter().enumerate() {
            let n = i + 1;
            let script: Script = object(value.get().as_bytes())
                .map_err(|why| format!("mod.json script {n}: {why}"))?;
            let source = text(&mut files, &script.file, ".lua")
                .map_err(|why| format!("Script {n}: {why}"))?;
            let events: Vec<_> = script.events.iter().map(String::as_str).collect();
            scripts.push(
                gameplay::Program::compile(&source, &events, script.every, script.units)
                    .map_err(|why| format!("Script {n} {}: {why}", script.file))?,
            );
        }
        let mut generators = Vec::new();
        for Named { name, file } in named(m.generators, "generator")? {
            let source = text(&mut files, &file, ".lua").map_err(|why| format!("{name}: {why}"))?;
            glasnost_mapgen::check_script(&source).map_err(|why| format!("{name}: {why}"))?;
            generators.push(Design {
                name: format!("Mod {name}"),
                source,
            });
        }
        let mut maps = Vec::new();
        let mut budget = layout::Budget::default();
        for Named { name, file } in named(m.maps, "map")? {
            let bytes = files
                .take(&file, ".map")
                .map_err(|why| format!("{name}: {why}"))?;
            maps.push(
                budget
                    .map(&name, bytes)
                    .map_err(|why| format!("{name}: {why}"))?,
            );
        }
        let art = if let Some(path) = m.art {
            if !path.eq_ignore_ascii_case("glasnost-art/pack.json") {
                return Err("Set art to glasnost-art/pack.json".into());
            }
            Some(Arc::new(art::Bundle::new(files.art())?))
        } else {
            None
        };
        let summary = [
            (!rules.is_empty(), "Rules"),
            (!scripts.is_empty(), "Gameplay Lua"),
            (ai.is_some(), "Lua AI"),
            (!maps.is_empty(), "Maps"),
            (!generators.is_empty(), "Generators"),
            (art.is_some(), "Art"),
        ]
        .into_iter()
        .filter_map(|(has, label)| has.then_some(label))
        .collect::<Vec<_>>()
        .join(" / ");
        Ok(Self {
            archive: Arc::from(bytes),
            name: m.name,
            summary,
            rules,
            ai,
            scripts,
            generators: generators.into(),
            maps: maps.into(),
            art,
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) mod tests;
