//! One local, explicit content selection. Only declared members reach their
//! respective hosts. The install's search path never sees the ZIP.

mod archive;
mod layout;
mod library;
#[cfg(not(target_arch = "wasm32"))]
pub mod pack;
use library::Budget;
pub use library::{ModLibrary, ModSet};

use std::sync::{Arc, Weak};

use bytes::Bytes;
use glasnost_net::lobby::content::{FileInfo, ModInfo, Scripts};
use glasnost_ui::mods::Contents;
use sha2::{Digest, Sha256};

use glasnost_ai::{gameplay, lua::Program};
use glasnost_mapgen::Pack;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;

use super::{RuleFiles, install::LocalMap};
use crate::art;
pub use crate::art::Bundle as PackageArt;
use archive::Files;
pub use archive::MAX_BYTES;

/// Maximum number of entries allowed in each dependency relation list.
pub const MAX_RELATIONS: usize = 8;

/// Base installation targeted by a mod package.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TargetGame {
    /// Compatible with any supported base installation.
    #[default]
    Any,
    /// Targets the Glasnost Free Pack.
    Free,
    /// Targets an installed copy of Yuri's Revenge.
    Yr,
}

impl TargetGame {
    /// Whether this mod declares no base-game restriction.
    pub fn is_any(&self) -> bool {
        *self == Self::Any
    }

    /// Lowercase manifest value.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::Free => "free",
            Self::Yr => "yr",
        }
    }

    /// Human-readable target label for UI and diagnostics.
    pub fn label(self) -> &'static str {
        match self {
            Self::Any => "Any",
            Self::Free => "Free Pack",
            Self::Yr => "Yuri's Revenge",
        }
    }

    /// Whether this target matches the mounted base installation pack.
    pub fn matches(self, pack: Pack) -> bool {
        match self {
            Self::Any => true,
            Self::Free => pack == Pack::Free,
            Self::Yr => pack == Pack::Yuri,
        }
    }
}

/// Optional manifest metadata, compatibility, and dependency declarations.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
pub struct Metadata {
    /// Optional stable lowercase slug for dependency matching.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    /// Optional ASCII version string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// Optional author string.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub author: Option<String>,
    /// Optional short single-line summary.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    /// Base installation targeted by this mod.
    #[serde(skip_serializing_if = "TargetGame::is_any")]
    pub target_game: TargetGame,
    /// Mod IDs that must be enabled and loaded before this mod.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub requires: Vec<String>,
    /// Mod IDs that cannot be enabled together with this mod.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub conflicts: Vec<String>,
    /// Mod IDs that, if also enabled, must load before this mod.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub load_after: Vec<String>,
}

impl Metadata {
    /// Whether no optional metadata, compatibility, or dependency field was declared.
    pub fn is_empty(&self) -> bool {
        self.id.is_none()
            && self.version.is_none()
            && self.author.is_none()
            && self.description.is_none()
            && self.target_game.is_any()
            && self.requires.is_empty()
            && self.conflicts.is_empty()
            && self.load_after.is_empty()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    schema: u32,
    name: String,
    #[serde(default, deserialize_with = "present")]
    id: Option<String>,
    #[serde(default, deserialize_with = "present")]
    version: Option<String>,
    #[serde(default, deserialize_with = "present")]
    author: Option<String>,
    #[serde(default, deserialize_with = "present")]
    description: Option<String>,
    #[serde(default, deserialize_with = "present")]
    target_game: Option<TargetGame>,
    #[serde(default)]
    requires: Vec<String>,
    #[serde(default)]
    conflicts: Vec<String>,
    #[serde(default)]
    load_after: Vec<String>,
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
    #[serde(default, deserialize_with = "present")]
    vehicle_destroyed: Option<Box<RawValue>>,
}

impl Manifest {
    fn parse(manifest: &[u8], verified: Option<&ModInfo>) -> Result<Self, String> {
        let m: Self = object(manifest).map_err(|why| format!("mod.json: {why}"))?;
        if m.schema != 1 {
            return Err("mod.json: expected schema 1".into());
        }
        label(&m.name, 32).map_err(|why| format!("mod.json: {why}"))?;
        if let Some(id) = &m.id
            && !valid_slug(id)
        {
            return Err(
                "mod.json id: use 1-48 lowercase letters, digits, dots, underscores or hyphens starting with a letter or digit"
                    .into(),
            );
        }
        if let Some(version) = &m.version
            && !valid_version(version)
        {
            return Err(
                "mod.json version: use 1-32 ASCII version characters starting with a letter or digit"
                    .into(),
            );
        }
        if let Some(author) = &m.author
            && !valid_metadata_text(author, 48)
        {
            return Err(
                "mod.json author: use 1-48 printable ASCII characters without leading or trailing spaces"
                    .into(),
            );
        }
        if let Some(description) = &m.description
            && !valid_metadata_text(description, 160)
        {
            return Err(
                "mod.json description: use 1-160 printable ASCII characters without leading or trailing spaces"
                    .into(),
            );
        }
        let fallback = fallback_id(&m.name);
        let self_id = m.id.as_deref().unwrap_or(&fallback);
        validate_relations("requires", &m.requires, self_id)?;
        validate_relations("conflicts", &m.conflicts, self_id)?;
        validate_relations("load_after", &m.load_after, self_id)?;
        for conflict in &m.conflicts {
            if m.requires.iter().any(|r| r == conflict) {
                return Err(format!(
                    "mod.json conflicts: '{conflict}' cannot also be in requires"
                ));
            }
            if m.load_after.iter().any(|l| l == conflict) {
                return Err(format!(
                    "mod.json conflicts: '{conflict}' cannot also be in load_after"
                ));
            }
        }
        // A validated offer bounds the combined script count. Compare
        // declarations before parsing rules, compiling code or decoding maps.
        if verified.is_some_and(|info| {
            m.name != info.name
                || m.ai.is_some() != info.scripts.ai
                || m.scripts.len() != usize::from(info.scripts.gameplay)
                || m.generators.is_empty() == info.scripts.generators
        }) {
            return Err("The received mod does not match its description.".into());
        }
        if m.scripts.len() > gameplay::MAX_SCRIPTS {
            return Err(format!(
                "Use at most {} gameplay scripts",
                gameplay::MAX_SCRIPTS
            ));
        }
        if m.rules.is_empty()
            && m.ai.is_none()
            && m.scripts.is_empty()
            && m.generators.is_empty()
            && m.maps.is_empty()
            && m.art.is_none()
            && m.vehicle_destroyed.is_none()
        {
            return Err(
                "mod.json: declare rules, ai, scripts, generators, maps, art or vehicle_destroyed"
                    .into(),
            );
        }
        Ok(m)
    }
}

fn effect_grid(raw: &RawValue) -> Result<art::EffectGrid, String> {
    object(raw.get().as_bytes()).map_err(|why| format!("mod.json vehicle_destroyed: {why}"))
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
    /// A separately opened file need not use the installed menu's rules.
    pub bind_base_sounds: bool,
}

/// A checked, immutable snapshot. No VM, handles or host file names.
pub struct ModPackage {
    /// Original validated bytes, never reopened by path when sharing.
    pub(super) archive: Bytes,
    file: FileInfo,
    usage: archive::Usage,
    layouts: layout::Budget,
    name: String,
    fallback_id: String,
    metadata: Metadata,
    pub(super) rules: RuleFiles,
    pub(super) ai: Option<Program>,
    pub(super) scripts: Vec<gameplay::Program>,
    pub(super) generators: Vec<Arc<Design>>,
    pub(super) maps: Vec<Arc<LocalMap>>,
    pub(super) art: Option<Arc<art::Bundle>>,
    pub(super) vehicle_destroyed: Option<art::Sheet>,
}

impl std::fmt::Debug for ModPackage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ModPackage")
            .field("name", &self.name)
            .finish_non_exhaustive()
    }
}

fn label(name: &str, max: usize) -> Result<(), String> {
    if !glasnost_net::lobby::content::valid_label(name, max) {
        return Err(format!(
            "Use a name of 1-{max} letters, digits, spaces or simple punctuation"
        ));
    }
    Ok(())
}

fn valid_slug(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=48).contains(&bytes.len())
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes[1..].iter().all(|b| {
            b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-')
        })
}

fn valid_version(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=32).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes[1..]
            .iter()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'+' | b'_' | b'-'))
}

fn valid_metadata_text(s: &str, max: usize) -> bool {
    let bytes = s.as_bytes();
    (1..=max).contains(&bytes.len())
        && bytes[0] != b' '
        && bytes[bytes.len() - 1] != b' '
        && bytes.iter().all(|b| (0x20..=0x7E).contains(b))
}

fn fallback_id(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut dash = false;
    for b in name.bytes() {
        if b.is_ascii_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            out.push(b.to_ascii_lowercase() as char);
            dash = false;
        } else {
            dash = true;
        }
    }
    out
}

fn validate_relations(field: &str, items: &[String], self_id: &str) -> Result<(), String> {
    if items.len() > MAX_RELATIONS {
        return Err(format!(
            "mod.json {field}: use at most {MAX_RELATIONS} entries"
        ));
    }
    for (i, item) in items.iter().enumerate() {
        if !valid_slug(item) {
            return Err(format!("mod.json {field}: invalid mod id"));
        }
        if !self_id.is_empty() && item == self_id {
            return Err(format!("mod.json {field}: a mod cannot reference itself"));
        }
        if items[..i].iter().any(|prev| prev == item) {
            return Err(format!("mod.json {field}: duplicate mod id '{item}'"));
        }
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

const MAX_NAMED: usize = 16;

fn parse_named_entries(
    raw: Vec<Box<RawValue>>,
    role: &str,
    prior: usize,
) -> Result<Vec<Named>, String> {
    if raw.len() + prior > MAX_NAMED {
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
        .filter(|s| s.starts_with("Rules ") || s.contains(" - Rules "))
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

/// Host previews use the same layout checks as downloaded maps. This
/// also returns the picker facts so successful previews need only one parse.
pub(super) fn check_layout(bytes: &[u8]) -> Result<(super::install::MapInfo, u32), String> {
    layout::Budget::default().check(bytes)
}

/// Only the bounded layout grammar is allowed for shared generator results.
pub(super) fn shared_layout(bytes: Vec<u8>) -> Result<LocalMap, String> {
    let mut map = layout::Budget::default().map("Generated", bytes)?;
    map.entry.label = "Generated map".into();
    Ok(map)
}

/// Browser test milestones for the first ZIP of a room transfer.
#[cfg(target_arch = "wasm32")]
pub(super) enum Expansion {
    Yielded,
    Cancelled,
    Complete,
}

/// A room or manager can close while a loader is expanding an archive.
/// Limit uninterrupted browser work even for one large compressed member.
#[derive(Default)]
pub(super) struct Work {
    lifetime: Option<Weak<()>>,
    processed: usize,
    #[cfg(target_arch = "wasm32")]
    pub(super) on_expand: Option<Box<dyn Fn(Expansion)>>,
}

impl Work {
    pub(super) fn until_cancelled(lifetime: Weak<()>) -> Self {
        Self {
            lifetime: Some(lifetime),
            ..Self::default()
        }
    }

    pub(super) fn check(&self) -> Result<(), String> {
        if self
            .lifetime
            .as_ref()
            .is_some_and(|t| t.upgrade().is_none())
        {
            return Err("Mod import cancelled.".into());
        }
        Ok(())
    }

    /// Match attachments and loose ZIPs use the same chunked checksum
    /// and cancellation budget. Large embedded archives must not block
    /// the browser while it is showing the file dialog.
    pub(super) async fn file_info(&mut self, bytes: &[u8]) -> Result<FileInfo, String> {
        let mut hash = Sha256::new();
        for chunk in bytes.chunks(512 * 1024) {
            hash.update(chunk);
            self.checkpoint(chunk.len()).await?;
        }
        Ok(FileInfo {
            len: bytes.len() as u32,
            digest: hash.finalize().into(),
        })
    }

    /// Return whether this call reached a yield point.
    async fn checkpoint(&mut self, bytes: usize) -> Result<bool, String> {
        self.processed += bytes;
        if self.processed >= 2 * 1024 * 1024 {
            self.pause().await?;
            return Ok(true);
        }
        self.check()?;
        Ok(false)
    }

    pub(super) async fn pause(&mut self) -> Result<(), String> {
        self.processed = 0;
        #[cfg(target_arch = "wasm32")]
        if let Some(window) = web_sys::window() {
            // A timer also runs in a background tab.
            let turn = js_sys::Promise::new(&mut |resolve, reject| {
                if let Err(e) =
                    window.set_timeout_with_callback_and_timeout_and_arguments_0(&resolve, 0)
                {
                    let _ = reject.call1(&wasm_bindgen::JsValue::UNDEFINED, &e);
                }
            });
            let _ = wasm_bindgen_futures::JsFuture::from(turn).await;
        }
        self.check()
    }
}

impl ModPackage {
    /// Display name from the validated manifest.
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Explicit stable slug from the validated manifest, if declared.
    pub fn id(&self) -> Option<&str> {
        self.metadata.id.as_deref()
    }

    /// Explicit `id` if present, otherwise the normalized fallback slug derived from `name`.
    pub fn effective_id(&self) -> &str {
        self.metadata.id.as_deref().unwrap_or(&self.fallback_id)
    }

    /// Optional version string from the validated manifest.
    pub fn version(&self) -> Option<&str> {
        self.metadata.version.as_deref()
    }

    /// Optional author string from the validated manifest.
    pub fn author(&self) -> Option<&str> {
        self.metadata.author.as_deref()
    }

    /// Optional short single-line summary from the validated manifest.
    pub fn description(&self) -> Option<&str> {
        self.metadata.description.as_deref()
    }

    /// Target base installation declared by the manifest (defaults to [`TargetGame::Any`]).
    pub fn target_game(&self) -> TargetGame {
        self.metadata.target_game
    }

    /// Declared required mod IDs.
    pub fn requires(&self) -> &[String] {
        &self.metadata.requires
    }

    /// Declared conflicting mod IDs.
    pub fn conflicts(&self) -> &[String] {
        &self.metadata.conflicts
    }

    /// Declared load-order dependencies.
    pub fn load_after(&self) -> &[String] {
        &self.metadata.load_after
    }

    /// Optional metadata, compatibility, and dependency declarations.
    pub fn metadata(&self) -> &Metadata {
        &self.metadata
    }

    pub(super) fn contents(&self) -> Contents {
        Contents {
            rules: !self.rules.is_empty(),
            gameplay: self.scripts.len(),
            ai: self.ai.is_some(),
            maps: !self.maps.is_empty(),
            generators: !self.generators.is_empty(),
            art: self.art.is_some() || self.vehicle_destroyed.is_some(),
        }
    }

    pub(super) fn info(&self) -> ModInfo {
        ModInfo {
            name: self.name.clone(),
            zip: self.file,
            scripts: Scripts {
                ai: self.ai.is_some(),
                gameplay: self.scripts.len() as u8,
                generators: !self.generators.is_empty(),
            },
        }
    }

    /// Read one standalone ZIP for the authoring tools.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn read(path: &std::path::Path) -> Result<Self, String> {
        Self::standalone(Self::read_file(path, MAX_BYTES)?)
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn read_file(path: &std::path::Path, limit: usize) -> Result<Bytes, String> {
        use std::{fs, io::Read};

        let io = |_| "Cannot read the selected mod ZIP";
        let info = fs::metadata(path).map_err(io)?;
        if !info.is_file() {
            return Err("Choose a regular ZIP file".into());
        }
        if info.len() > limit as u64 {
            return Err("Use at most 64 MiB of ZIPs. Remove an unused mod.".into());
        }
        let mut bytes = Vec::with_capacity(info.len() as usize);
        fs::File::open(path)
            .map_err(io)?
            .take(limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(io)?;
        Ok(bytes.into())
    }

    /// Validate a borrowed ZIP and compile scripts without running them.
    #[cfg(not(target_arch = "wasm32"))]
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err("Choose a ZIP no larger than 64 MiB".into());
        }
        Self::standalone(Bytes::copy_from_slice(bytes))
    }

    #[cfg(not(target_arch = "wasm32"))]
    fn standalone(bytes: Bytes) -> Result<Self, String> {
        pollster::block_on(Box::pin(Self::parse_buffer(
            bytes,
            &Budget::default(),
            None,
            &mut Work::default(),
        )))
    }

    /// Local inputs are hashed once here. A room has already checked each
    /// digest incrementally as the transfer arrived.
    async fn parse_buffer(
        bytes: Bytes,
        prior: &Budget,
        verified: Option<&ModInfo>,
        work: &mut Work,
    ) -> Result<Self, String> {
        work.check()?;
        if bytes.len() > prior.remaining() {
            return Err("Use at most 64 MiB of ZIPs. Remove an unused mod.".into());
        }
        let file = if let Some(info) = verified {
            info.zip
        } else {
            work.file_info(&bytes).await?
        };
        let (files, usage) = Files::read(&bytes, prior.zip, work)
            .await
            .map_err(|e| diagnostic(&e))?;
        Self::load(files, bytes, file, usage, prior, verified, work)
            .await
            .map_err(|e| diagnostic(&e))
    }

    async fn load(
        mut files: Files,
        bytes: Bytes,
        file: FileInfo,
        usage: archive::Usage,
        prior: &Budget,
        verified: Option<&ModInfo>,
        work: &mut Work,
    ) -> Result<Self, String> {
        let manifest = files
            .take("mod.json", ".json")
            .map_err(|_| "Put mod.json at the root of the ZIP")?;
        let m = Manifest::parse(&manifest, verified)?;
        let mut rules = RuleFiles::default();
        for (i, path) in m.rules.iter().enumerate() {
            let file = path
                .rsplit('/')
                .next()
                .filter(|s| crate::art::valid_name(s))
                .unwrap_or("(invalid name)");
            let layer = format!("{} - Rules {} {file:.48}", m.name, i + 1);
            let source = files
                .take_rule(path)
                .map_err(|why| format!("{layer}: {why}"))?;
            work.checkpoint(source.len()).await?;
            rules.push_after(&prior.rules, &layer, source)?;
        }
        work.checkpoint(64 * 1024).await?;
        let ai =
            m.ai.map(|path| {
                let source = text(&mut files, &path, ".lua").map_err(|why| format!("AI: {why}"))?;
                Program::compile(&source).map_err(|why| format!("AI: {why}"))
            })
            .transpose()?;
        let mut scripts = Vec::new();
        for (i, value) in m.scripts.iter().enumerate() {
            work.checkpoint(64 * 1024).await?;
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
        for Named { name, file } in parse_named_entries(m.generators, "generator", prior.designs)? {
            let source = text(&mut files, &file, ".lua").map_err(|why| format!("{name}: {why}"))?;
            work.checkpoint(source.len().max(128 * 1024)).await?;
            glasnost_mapgen::check_script(&source).map_err(|why| format!("{name}: {why}"))?;
            generators.push(Arc::new(Design {
                name: format!("Mod {name}"),
                source,
            }));
        }
        let mut maps = Vec::new();
        let mut budget = prior.layouts;
        for Named { name, file } in parse_named_entries(m.maps, "map", prior.maps)? {
            let bytes = files
                .take(&file, ".map")
                .map_err(|why| format!("{name}: {why}"))?;
            work.checkpoint(bytes.len().max(256 * 1024)).await?;
            maps.push(Arc::new(
                budget
                    .map(&name, bytes)
                    .map_err(|why| format!("{name}: {why}"))?,
            ));
        }
        let vehicle_destroyed = if let Some(raw) = m.vehicle_destroyed {
            let grid = effect_grid(&raw)?;
            let data = files.take(&grid.file, ".png")?;
            work.checkpoint(data.len()).await?;
            let sheet = grid
                .decode(&data)
                .map_err(|why| format!("vehicle_destroyed: {why}"))?;
            if sheet.scale > 1 {
                let pixels = sheet.image_pixels();
                if prior.hd_effect_pixels.saturating_add(pixels) > library::MAX_HD_EFFECT_PIXELS {
                    return Err(
                        "vehicle_destroyed: combined HD effect sheets exceed 16M pixel budget"
                            .into(),
                    );
                }
            }
            Some(sheet)
        } else {
            None
        };
        let art = if let Some(path) = m.art {
            if !path.eq_ignore_ascii_case("glasnost-art/pack.json") {
                return Err("Set art to glasnost-art/pack.json".into());
            }
            Some(Arc::new(art::Bundle::new(files.art())?))
        } else {
            None
        };
        let fallback_id = fallback_id(&m.name);
        let metadata = Metadata {
            id: m.id,
            version: m.version,
            author: m.author,
            description: m.description,
            target_game: m.target_game.unwrap_or_default(),
            requires: m.requires,
            conflicts: m.conflicts,
            load_after: m.load_after,
        };
        Ok(Self {
            archive: bytes,
            file,
            usage,
            layouts: budget.since(prior.layouts),
            name: m.name,
            fallback_id,
            metadata,
            rules,
            ai,
            scripts,
            generators,
            maps,
            art,
            vehicle_destroyed,
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
pub(super) mod tests;
