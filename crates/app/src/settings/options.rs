//! Local match preferences (design #629). Each mod.options line is JSON
//! `[format, effective_id, manifest_version_or_null, zip_sha256, [[key, value], ...]]`.
//! Rows are newest first. Only the exact verified ZIP supplies the domains.

use crate::game::mod_package::{ModPackage, ModSet, valid_version};
use glasnost_sim::mod_options::{
    MAX_PER_MOD, ModOptions, Value, valid_choice_id, valid_key, valid_mod_id,
};
use serde_json::value::RawValue;

// nocite: design #629, independent version and storage budget including line framing.
const FORMAT: u8 = 1;
const MAX_ROWS: usize = 32;
const MAX_LINE: usize = 4096;
const MAX_BYTES: usize = MAX_ROWS * MAX_LINE;
const PREFIX: &str = "mod.options=";

#[derive(Clone, Debug, PartialEq, Eq)]
struct Identity {
    id: String,
    version: Option<String>,
    sha256: String,
}

impl Identity {
    fn of(package: &ModPackage) -> Self {
        Self {
            id: package.effective_id().into(),
            version: package.version().map(str::to_owned),
            sha256: package.sha256_hex(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    owner: Identity,
    values: Vec<(String, Value)>,
}

impl Row {
    fn parse(json: &str) -> Option<Self> {
        // The entire line is bounded before parsing. Borrow the original
        // values so that an invalid scalar spoils only its own preference.
        type RawRow<'a> = (
            u8,
            &'a str,
            Option<&'a str>,
            &'a str,
            Vec<(&'a str, &'a RawValue)>,
        );
        let (format, id, version, digest, entries): RawRow<'_> = serde_json::from_str(json).ok()?;
        if format != FORMAT
            || !valid_mod_id(id)
            || version.is_some_and(|s| !valid_version(s))
            || entries.len() > MAX_PER_MOD
        {
            return None;
        }
        let sha256 = glasnost_net::sim::hex(&glasnost_net::sim::hash_from_hex(digest)?);
        let mut values = Vec::new();
        for (i, &(key, raw)) in entries.iter().enumerate() {
            if entries[..i].iter().any(|&(other, _)| other == key) {
                return None;
            }
            if valid_key(key)
                && let Ok(value) = serde_json::from_str::<Value>(raw.get())
                && !matches!(&value, Value::Enum(id) if !valid_choice_id(id))
            {
                values.push((key.to_owned(), value));
            }
        }
        let owner = Identity {
            id: id.into(),
            version: version.map(str::to_owned),
            sha256,
        };
        Some(Self { owner, values })
    }
}

/// Keep duplicate identities marked until all rows have been seen. Even a
/// third occurrence cannot restore a choice from an ambiguous row.
#[derive(Default)]
pub(super) struct Reader {
    bytes: usize,
    rows: Vec<Row>,
}

impl Reader {
    pub(super) fn read(&mut self, line_len: usize, json: &str) {
        let bytes = line_len.saturating_add(1);
        self.bytes = self.bytes.saturating_add(bytes);
        if bytes > MAX_LINE || self.bytes > MAX_BYTES {
            return;
        }
        let Some(row) = Row::parse(json) else { return };
        if let Some(old) = self.rows.iter_mut().find(|r| r.owner == row.owner) {
            old.values.clear();
        } else if self.rows.len() < MAX_ROWS {
            self.rows.push(row);
        }
    }

    pub(super) fn finish(mut self) -> OptionPreferences {
        self.rows.retain(|row| !row.values.is_empty());
        OptionPreferences(self.rows)
    }
}

/// Recently edited local options, separate from tickets and frozen games.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct OptionPreferences(Vec<Row>);

impl OptionPreferences {
    /// Seed a fresh local setup. Absent or incompatible values retain
    /// individual manifest defaults. Reading never changes eviction order.
    pub(crate) fn resolve(&self, set: &ModSet) -> ModOptions {
        let mut values = set.option_defaults();
        for package in set.option_packages() {
            let owner = Identity::of(package);
            let Some(row) = self.0.iter().find(|r| r.owner == owner) else {
                continue;
            };
            for option in package.options() {
                let c = &option.constraint;
                if let Some((_, value)) = row.values.iter().find(|(k, _)| k == &c.key)
                    && c.domain.accepts(value)
                {
                    values
                        .set(&c.mod_id, &c.key, value.clone())
                        .expect("validated manifest default");
                }
            }
        }
        values
    }

    /// Record a complete, locally edited setup. The caller owns edit
    /// provenance. Reject a mismatched setup atomically before encoding any
    /// owner, and leave the recency of unedited packages alone.
    pub(crate) fn remember(&mut self, set: &ModSet, values: &ModOptions) {
        if set.option_constraints().validate(values).is_err() {
            return;
        }
        let previous = self.resolve(set);
        for package in set.option_packages() {
            let id = package.effective_id();
            let changed = values
                .as_slice()
                .iter()
                .zip(previous.as_slice())
                .any(|(new, old)| new.mod_id == id && new != old);
            let owner = Identity::of(package);
            let entries = values
                .as_slice()
                .iter()
                .filter(|v| v.mod_id == id)
                .map(|v| (v.key.clone(), v.value.clone()))
                .collect();
            if changed {
                self.0.retain(|row| row.owner != owner);
                self.0.insert(
                    0,
                    Row {
                        owner,
                        values: entries,
                    },
                );
            } else if let Some(row) = self.0.iter_mut().find(|row| row.owner == owner) {
                // Drop stale keys and replace invalid values even if the
                // actual edit was made in a different package.
                row.values = entries;
            }
        }
        // The active set has at most MAX_OPTIONS owners. Never let a change
        // in one of them reset a different active choice (or invalidate a
        // generated layout) merely because the latter was edited long ago.
        if self.0.len() > MAX_ROWS {
            let active: Vec<_> = set.option_packages().map(Identity::of).collect();
            while self.0.len() > MAX_ROWS {
                let inactive = self
                    .0
                    .iter()
                    .rposition(|row| !active.contains(&row.owner))
                    .expect("active owners fit the preference budget");
                self.0.remove(inactive);
            }
        }
    }

    pub(super) fn write_to(&self, text: &mut String) {
        // No archive access on unrelated settings writes. Rows come only
        // from the bounded reader or the validated local edit above.
        for row in self.0.iter().take(MAX_ROWS) {
            let owner = &row.owner;
            let fields = (
                FORMAT,
                &owner.id,
                &owner.version,
                &owner.sha256,
                &row.values,
            );
            if let Ok(json) = serde_json::to_string(&fields)
                && PREFIX.len() + json.len() < MAX_LINE
            {
                text.push_str(PREFIX);
                text.push_str(&json);
                text.push('\n');
            }
        }
    }
}
