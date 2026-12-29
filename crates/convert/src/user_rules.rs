//! Player-selected JSONC rules. The file addresses the typed gameplay data
//! *after* the pack, mode and map have been converted (PLAN.md 4.6).
//! Registries and their companion type indices are maintained here, so an
//! author never has to assign an index or edit the raw import.
//!
//! See docs/game/rules-files.md for the format and the scope of replacement.

mod media;
mod records;
mod references;

use std::collections::BTreeMap;
use std::sync::Arc;

use glasnost_rules::jsonc::{self, Member, Node, Span, Value};
use glasnost_rules::layers::Layers;
use glasnost_rules::resolve::{Provenance, Resolver, Source};
use glasnost_rules::schema::SCHEMA_VERSION;
use glasnost_rules::{ResolveOptions, Resolved};
use sha2::{Digest, Sha256};

use crate::kinds::Kind;
use records::{Record, Registry};

/// Maximum combined UTF-8 bytes selected for one run.
pub const MAX_BYTES: usize = 16 * 1024 * 1024;
/// Maximum number of files selected for one run.
pub const MAX_FILES: usize = 32;

// Bound small JSON values independently of byte length, and the number
// of extra records that can duplicate a pack's full media metadata.
const MAX_VALUES: usize = 250_000;
const MAX_ALIASES: usize = 1024;

/// A snapshot of the files selected for this run, shared by menu and match
/// loads. No path is opened by the importer or by the simulation.
#[derive(Clone, Default)]
pub struct RuleFiles {
    files: Vec<Arc<File>>,
    bytes: usize,
    values: usize,
    aliases: usize,
}

// The files can contain private imported data.
impl std::fmt::Debug for RuleFiles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RuleFiles")
            .field("count", &self.files.len())
            .field("bytes", &self.bytes)
            .finish()
    }
}

struct File {
    name: String,
    text: String,
    replace: bool,
    patch: Node,
    records: Vec<Record>,
    digest: [u8; 32],
}

fn at(name: &str, text: &str, span: Span, why: impl std::fmt::Display) -> String {
    let (line, col) = jsonc::line_col(text, span.start);
    format!("{name}:{line}:{col}: {why}")
}

fn object_mut(node: &mut Node) -> Result<&mut Vec<Member>, String> {
    match &mut node.value {
        Value::Object(m) => Ok(m),
        _ => Err("expected an object".into()),
    }
}

// The resolver records a path for every leaf. Bound the total path as
// well as one key before creating those histories or writing a digest.
fn check_shape(node: &Node, depth: usize, path: usize) -> Result<(), (Span, &'static str)> {
    if depth > 32 {
        return Err((node.span, "rules nesting exceeds 32 levels"));
    }
    match &node.value {
        Value::Object(members) => {
            for m in members {
                if m.key.len() > 255 {
                    return Err((m.key_span, "a rules key exceeds 255 bytes"));
                }
                if path + m.key.len() > 512 {
                    return Err((m.key_span, "nested rules keys exceed 512 bytes"));
                }
                check_shape(&m.value, depth + 1, path + m.key.len())?;
            }
        }
        Value::Array(values) => {
            for v in values {
                check_shape(v, depth + 1, path)?;
            }
        }
        _ => {}
    }
    Ok(())
}

impl File {
    fn parse(name: String, text: String, limit: usize) -> Result<(Self, usize), String> {
        let error = |span, msg: &str| at(&name, &text, span, msg);
        let (mut patch, count) = jsonc::parse_limited(&text, limit).map_err(|e| {
            if matches!(e.kind, jsonc::ErrorKind::BareDecimal) {
                error(e.span, r#"quote decimal values, for example "1.5""#)
            } else {
                at(&name, &text, e.span, e)
            }
        })?;
        check_shape(&patch, 0, 0).map_err(|(span, why)| error(span, why))?;
        let root = patch
            .members()
            .ok_or_else(|| error(patch.span, "expected a rules object"))?;
        let schema = patch
            .get("schema")
            .ok_or_else(|| error(patch.span, "missing schema"))?;
        if !matches!(&schema.value, Value::Integer(i) if i.to_i64() == Some(i64::from(SCHEMA_VERSION)))
        {
            return Err(error(
                schema.span,
                &format!("expected schema {SCHEMA_VERSION}"),
            ));
        }
        let mode = patch
            .get("mode")
            .ok_or_else(|| error(patch.span, "missing mode (patch or replace)"))?;
        let replace = match mode.as_str() {
            Some("patch") => false,
            Some("replace") => true,
            _ => return Err(error(mode.span, "mode must be \"patch\" or \"replace\"")),
        };
        for m in root {
            match m.key.as_str() {
                "schema" | "mode" | "sim" | "sides" | "colours" => {}
                "globals" => {
                    if let Some(fields) = m.value.members()
                        && let Some(field) = fields.iter().find(|f| f.key != "quirks")
                    {
                        return Err(error(
                            field.key_span,
                            "only quirks belong in globals. Use sim.general for game settings",
                        ));
                    }
                    // spec: S-0010 claim 4, S-0518 claim 16. The schema
                    // retains these names for older rulesets, but only
                    // the importer reads them, before our first layer.
                    if let Some(quirks) = m.value.get("quirks") {
                        for key in ["role_one_past_end", "prism_modifier_reread_scale"] {
                            if let Some(value) = quirks.get(key) {
                                return Err(error(
                                    value.span,
                                    &format!("globals.quirks.{key} affects import only"),
                                ));
                            }
                        }
                    }
                }
                _ => {
                    return Err(error(
                        m.key_span,
                        &format!("unknown rules section {:?}", m.key),
                    ));
                }
            }
        }
        // Keep order (it registers new IDs), ignore paths, comments and spacing.
        let digest = Sha256::digest(jsonc::write(&patch).as_bytes()).into();
        let fields = object_mut(&mut patch)?;
        fields.retain(|m| m.key != "mode");
        let mut records = Vec::new();
        if let Some(sim) = fields.iter_mut().find(|m| m.key == "sim") {
            let span = sim.value.span;
            let kinds =
                object_mut(&mut sim.value).map_err(|_| error(span, "sim must be an object"))?;
            for k in kinds {
                records::read(k, replace, &mut records).map_err(|(span, why)| error(span, &why))?;
            }
        }
        Ok((
            Self {
                name,
                text,
                replace,
                patch,
                records,
                digest,
            },
            count,
        ))
    }

    fn source(&self) -> Source<'_> {
        Source {
            layer: "user rules",
            file: &self.name,
            text: &self.text,
        }
    }

    fn error(&self, span: Span, message: impl std::fmt::Display) -> String {
        at(&self.name, &self.text, span, message)
    }
}

impl RuleFiles {
    /// Add one explicitly selected file. The name is for diagnostics only.
    pub fn push(&mut self, name: &str, text: String) -> Result<(), String> {
        self.push_after(&Self::default(), name, text)
    }

    /// Parse an independent package while charging the budget already held
    /// by the rest of the library, before allocating the JSON tree.
    pub fn push_after(&mut self, prior: &Self, name: &str, text: String) -> Result<(), String> {
        let name = name.rsplit(['/', '\\']).next().unwrap_or(name);
        let name: String = name.chars().filter(|c| !c.is_control()).take(96).collect();
        if self.files.len() + prior.files.len() >= MAX_FILES
            || self
                .remaining()
                .checked_sub(prior.bytes)
                .is_none_or(|left| text.len() > left)
        {
            return Err(format!(
                "{name}: select at most 32 rules files totalling at most 16 MiB"
            ));
        }
        let remaining = MAX_VALUES.saturating_sub(self.values + prior.values);
        let (file, count) = File::parse(name, text, remaining)?;
        let aliases = file
            .records
            .iter()
            .filter(|r| r.art.is_some() || r.copy.is_some() || r.legacy.is_some())
            .count();
        if self.aliases + prior.aliases + aliases > MAX_ALIASES {
            return Err(format!(
                "{}: at most {MAX_ALIASES} copied or aliased records per run",
                file.name
            ));
        }
        self.aliases += aliases;
        self.values += count;
        self.bytes += file.text.len();
        self.files.push(Arc::new(file));
        Ok(())
    }

    /// Append already checked inputs in order. Even layers superseded by a
    /// replacement count against the limits. No source or syntax tree is copied.
    pub fn append(&mut self, other: &Self) -> Result<(), String> {
        if self.files.len() + other.files.len() > MAX_FILES || other.bytes > self.remaining() {
            return Err("select at most 32 rules files totalling at most 16 MiB".into());
        }
        if self.values + other.values > MAX_VALUES {
            return Err(format!("select at most {MAX_VALUES} rules values"));
        }
        if self.aliases + other.aliases > MAX_ALIASES {
            return Err(format!(
                "select at most {MAX_ALIASES} copied or aliased records"
            ));
        }
        self.files.extend(other.files.iter().cloned());
        self.bytes += other.bytes;
        self.values += other.values;
        self.aliases += other.aliases;
        Ok(())
    }

    /// Whether this selection discards preceding rule layers.
    pub fn replaces_base(&self) -> bool {
        self.files.iter().any(|f| f.replace)
    }

    /// Byte budget left for the host's next bounded read.
    pub fn remaining(&self) -> usize {
        MAX_BYTES - self.bytes
    }

    /// Whether this is an ordinary game without custom rules.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    fn active(&self) -> &[Arc<File>] {
        let first = self.files.iter().rposition(|f| f.replace).unwrap_or(0);
        &self.files[first..]
    }

    /// A lobby checks the inputs as well as the resolved base. A patch
    /// that changes nothing in the menu can still override a map value.
    /// The in-game handshake and saves check the final simulation hash.
    pub fn lobby_hash(&self, base: String) -> String {
        if self.is_empty() {
            return base;
        }
        let mut hash = Sha256::new();
        hash.update(b"glasnost user rules v1");
        hash.update(base);
        for f in self.active() {
            hash.update(f.digest);
        }
        hash.finalize().iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Resolve gameplay for setup. Replacement snapshots can contain
    /// map-only registrations and legacy references. Validate those
    /// against the actual map in [`Self::resolve_import`].
    pub fn resolve_menu(
        &self,
        base: (Node, Provenance),
        layers: Layers,
        options: ResolveOptions,
    ) -> Result<Resolved, String> {
        let legacy = self
            .active()
            .first()
            .filter(|f| !f.replace)
            .map(|_| references::LegacyLinks::read(base.0.get("sim")));
        let r = self.resolve(base, layers, options)?;
        if let Some(legacy) = legacy {
            legacy.check(self, &r)?;
        }
        Ok(r)
    }

    fn resolve(
        &self,
        base: (Node, Provenance),
        layers: Layers,
        options: ResolveOptions,
    ) -> Result<Resolved, String> {
        let files = self.active();
        let Some(first) = files.first() else {
            return glasnost_rules::resolve_ruleset_with(Some(base), &layers.sources(), options)
                .map_err(|e| e.to_string());
        };
        let mut resolver = if first.replace {
            drop(base);
            Resolver::default()
        } else {
            let mut r = Resolver::with_base(base.0, base.1);
            for s in layers.sources() {
                r.apply(&s).map_err(|e| e.to_string())?;
            }
            r
        };
        let mut registry = Registry::new(resolver.tree());
        for file in files {
            registry.apply(&mut resolver, file)?;
        }
        let resolved =
            glasnost_rules::finish_ruleset(resolver, options).map_err(|e| self.diagnostic(e))?;
        // spec: S-0004. A sides array replaces the whole list. Validate
        // the surviving list against all countries, including later adds.
        let rules = &resolved.ruleset;
        if let Some((file, sides)) = files
            .iter()
            .rev()
            .find_map(|file| Some((file, file.patch.get("sides")?)))
        {
            let countries = rules.types.get("countries");
            for side in &rules.sides {
                for id in &side.members {
                    if !countries.is_some_and(|c| c.contains_key(id)) {
                        return Err(file.error(
                            sides.span,
                            format!("side {:?}: unknown country {id:?}", side.name),
                        ));
                    }
                }
            }
        }
        // spec: S-0009 Constants (no-overlay value), S-0112 Constants
        // and S-0401 claim 11. Spreading always uses twelve flat
        // positions. Keep the whole run inside the overlay index range.
        for (id, t) in &rules.sim.tiberiums {
            if let Some([p, f, s]) = t.image_run
                && (p < 0
                    || f != 12
                    || !matches!(s, 0 | 8)
                    || i64::from(p) + i64::from(f) + i64::from(s)
                        > i64::from(glasnost_map::NO_OVERLAY))
            {
                return Err(self.diagnostic_text(&format!(
                    "sim.tiberiums.{id}.image_run needs 12 flat and 0 or 8 sloped sprites within positions 0..=254"
                )));
            }
        }
        // spec: S-0201 claim 7, S-0412. Check only settings the player
        // supplied and kept. Leave the handling of pack defaults intact.
        let g = &rules.sim.general;
        for (field, invalid, expected) in [
            (
                "sim.general.lobby_game_speed",
                g.lobby_game_speed.is_some_and(|v| !(0..=6).contains(&v)),
                "between 0 and 6",
            ),
            (
                "sim.general.economy.money_increment",
                g.economy.money_increment.is_some_and(|v| v <= 0),
                "positive",
            ),
        ] {
            if invalid
                && let Some((file, span)) = files.iter().rev().find_map(|file| {
                    let value = field.split('.').try_fold(&file.patch, Node::get)?;
                    Some((file, value.span))
                })
            {
                return Err(file.error(span, format!("{field} must be {expected}")));
            }
        }
        Ok(resolved)
    }

    fn diagnostic(&self, error: glasnost_rules::Error) -> String {
        let files = self.active();
        let message = error.to_string();
        let short = message
            .split(", expected one of ")
            .next()
            .unwrap_or(&message);
        if let glasnost_rules::Error::Schema(e) = &error
            && let Some(span) = e.span
        {
            // Span offsets are local to a file. Confirm the offending value
            // against each fragment before assigning it a source location.
            // Remove tombstones here too, or a valid deletion can mask
            // the actual error later in the fragment.
            for f in files.iter().rev() {
                let fragment = Resolver::with_base(f.patch.clone(), Provenance::default());
                if let Ok((tree, _)) = fragment.finish()
                    && let Err(local) =
                        glasnost_rules::de::from_node::<glasnost_rules::schema::Ruleset>(&tree)
                    && local.span == Some(span)
                    && local.message == e.message
                {
                    return f.error(span, short);
                }
            }
        }
        self.diagnostic_text(short.trim())
    }

    /// Include the active basenames when a constraint involves several
    /// layers, such as a minimum and default set in different files.
    pub fn diagnostic_text(&self, message: &str) -> String {
        if self.is_empty() {
            return message.to_owned();
        }
        let names = self
            .active()
            .iter()
            .map(|f| f.name.as_str())
            .collect::<Vec<_>>()
            .join(", ");
        // The setup screen has room for only a few lines. Keep the
        // offending field and reason visible even for a long file stack.
        format!("{message} ({names})")
    }
}

// Set an existing integer on the export copy only. Omitted values keep
// their normal absent-key behavior.
fn set_integer(mut node: &mut Node, path: &str, value: i32) {
    for key in path.split('.') {
        let Value::Object(fields) = &mut node.value else {
            return;
        };
        let Some(m) = fields.iter_mut().find(|m| m.key == key) else {
            return;
        };
        node = &mut m.value;
    }
    *node = jsonc::integer(i128::from(value));
}

impl crate::Import {
    /// An editable replacement for the gameplay data active on this map.
    /// Include even registered types with no non-default fields. Their
    /// position is significant (S-0004). Never write import paths or notes.
    pub fn export_rules(&self, resolved: &Resolved) -> String {
        let tree = &resolved.tree;
        let mut root = vec![
            (
                "schema".to_owned(),
                jsonc::integer(i128::from(SCHEMA_VERSION)),
            ),
            ("mode".to_owned(), jsonc::string("replace")),
        ];
        for field in ["globals", "sides", "colours"] {
            if let Some(node) = tree.get(field) {
                root.push((field.to_owned(), node.clone()));
            }
        }
        let sim = tree.get("sim");
        let mut sections = Vec::new();
        for field in ["general", "land_types", "behaviours", "difficulty"] {
            if let Some(node) = sim.and_then(|s| s.get(field)) {
                let mut value = node.clone();
                // spec: S-0201 claim 7, S-0412. The lobby normalizes these
                // two pack values. Export their effective settings.
                if field == "general" {
                    let g = &resolved.ruleset.sim.general;
                    if let Some(speed) = g.lobby_game_speed {
                        set_integer(&mut value, "lobby_game_speed", speed.clamp(0, 6));
                    }
                    if let Some(step) = g.economy.money_increment {
                        set_integer(&mut value, "economy.money_increment", step.max(1));
                    }
                }
                sections.push((field.to_owned(), value));
            }
        }
        for kind in Kind::all().filter(|&k| k != Kind::Smudges) {
            let key = kind.key();
            let ids = resolved
                .ruleset
                .registries
                .get(key)
                .map_or(&[][..], Vec::as_slice);
            let by_id: BTreeMap<_, _> = sim
                .and_then(|s| s.get(key))
                .and_then(Node::members)
                .unwrap_or_default()
                .iter()
                .map(|m| (&m.key, &m.value))
                .collect();
            let records = ids.iter().enumerate().map(|(i, id)| {
                let mut record = by_id
                    .get(id)
                    .map_or_else(|| jsonc::object(std::iter::empty()), |&n| n.clone());
                let art = self.art_sources.get(&(kind, i)).map(|source| &source.id);
                let legacy = self.legacy_sources.get(key).and_then(|group| group.get(id));
                for (directive, source) in [("$art", art), ("$legacy", legacy)] {
                    if let Some(source) = source
                        && source != id
                        && let Value::Object(members) = &mut record.value
                    {
                        members.push(Member {
                            key: directive.into(),
                            key_span: Span::default(),
                            value: jsonc::string(source),
                        });
                    }
                }
                (id.clone(), record)
            });
            sections.push((key.to_owned(), jsonc::object(records)));
        }
        root.push(("sim".to_owned(), jsonc::object(sections)));
        format!(
            "// Local rules snapshot. Keep imported game data private.\n{}",
            jsonc::write(&jsonc::object(root))
        )
    }
}

#[cfg(test)]
mod composition {
    use super::*;

    #[test]
    fn appended_files_share_inputs_and_start_at_the_last_replacement() {
        let patch = r#"{"schema":1,"mode":"patch","sim":{}}"#;
        let mut early = RuleFiles::default();
        early.push("old", patch.into()).unwrap();
        let mut late = RuleFiles::default();
        late.push_after(&early, "snapshot", patch.replace("patch", "replace"))
            .unwrap();
        late.push_after(&early, "tail", patch.into()).unwrap();
        assert!(late.replaces_base());
        let hash = late.lobby_hash("base".into());
        early.append(&late).unwrap();
        assert_eq!(early.lobby_hash("base".into()), hash);
        assert!(Arc::ptr_eq(&early.files[1], &late.files[0]));
        assert_eq!(early.files.len(), 3);
        assert_eq!(early.active().len(), 2);
    }

    #[test]
    fn all_cumulative_budgets_are_inclusive_and_reject_without_mutating_the_inputs() {
        let text = r#"{"schema":1,"mode":"patch","sim":{"vehicles":{"Copy":{"$copy":"Base"}}}}"#;
        let mut tail = RuleFiles::default();
        tail.push("copy", text.into()).unwrap();
        assert_eq!(tail.aliases, 1);
        for (limit, mut prior) in [
            (
                "bytes",
                RuleFiles {
                    bytes: MAX_BYTES - tail.bytes,
                    ..Default::default()
                },
            ),
            (
                "values",
                RuleFiles {
                    values: MAX_VALUES - tail.values,
                    ..Default::default()
                },
            ),
            (
                "aliases",
                RuleFiles {
                    aliases: MAX_ALIASES - tail.aliases,
                    ..Default::default()
                },
            ),
        ] {
            let mut parsed = RuleFiles::default();
            parsed.push_after(&prior, "copy", text.into()).unwrap();
            assert!(
                parsed.push_after(&prior, "copy", text.into()).is_err(),
                "{limit}"
            );
            assert_eq!(parsed.files.len(), 1);
            prior.append(&tail).unwrap();
            assert!(prior.append(&tail).is_err(), "{limit}");
            assert_eq!(prior.files.len(), 1);
        }
    }
}
