//! Schema 1 match options (design #629). Declarations stay in authored order
//! for display. Only the canonical domains and values cross the lobby boundary.

use std::{collections::BTreeMap, fmt, sync::Arc};

use glasnost_sim::mod_options::{
    Constraint, Constraints, Domain, Entry, MAX_CHOICES, MAX_OPTIONS, MAX_PER_MOD, ModOptions,
    Value, valid_choice_id, valid_key, valid_mod_id,
};
use glasnost_ui::setup::ModOption;
use serde::{Deserialize, Deserializer, de};
use serde_json::value::RawValue;

use super::{ModPackage, object, present, valid_metadata_text};

// Borrow elements from the size-limited manifest. Avoid both a size-hint
// allocation and collecting an arbitrarily long list before checking its cap.
fn list(raw: &RawValue, limit: usize) -> Result<Vec<&RawValue>, String> {
    struct Bounded(usize);

    impl<'de> de::Visitor<'de> for Bounded {
        type Value = Vec<&'de RawValue>;

        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "an array of at most {} items", self.0)
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
            let mut items = Vec::new();
            while let Some(item) = seq.next_element()? {
                if items.len() == self.0 {
                    return Err(de::Error::invalid_length(items.len() + 1, &self));
                }
                items.push(item);
            }
            Ok(items)
        }
    }

    serde_json::Deserializer::from_str(raw.get())
        .deserialize_seq(Bounded(limit))
        .map_err(|_| format!("expected an array of at most {limit} items"))
}

// Read the original object once. In particular, retain duplicate-member
// detection and the original numeric lexemes regardless of where "type" occurs.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Spec<'a> {
    key: String,
    label: String,
    #[serde(default, deserialize_with = "present")]
    description: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(borrow)]
    default: &'a RawValue,
    #[serde(default, borrow, deserialize_with = "present")]
    min: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    max: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    step: Option<&'a RawValue>,
    #[serde(default, borrow, deserialize_with = "present")]
    choices: Option<&'a RawValue>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Choice {
    id: String,
    label: String,
}

fn integer(field: &str, raw: Option<&RawValue>) -> Result<i32, String> {
    raw.ok_or_else(|| format!("missing {field}"))?
        .get()
        .parse()
        .map_err(|_| format!("{field} must be a signed 32-bit JSON integer"))
}

fn choices(raw: &RawValue) -> Result<(Vec<String>, Vec<String>), String> {
    let items = list(raw, MAX_CHOICES).map_err(|why| format!("choices: {why}"))?;
    if items.len() < 2 {
        return Err("provide at least two choices".into());
    }
    let mut ids = Vec::new();
    let mut labels: Vec<String> = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        let n = i + 1;
        let Choice { id, label } =
            object(item.get().as_bytes()).map_err(|why| format!("choice {n}: {why}"))?;
        if !valid_choice_id(&id) || ids.contains(&id) {
            return Err(format!("choice {n}: invalid or duplicate id"));
        }
        if !valid_metadata_text(&label, 40) || labels.iter().any(|s| s.eq_ignore_ascii_case(&label))
        {
            return Err(format!("choice {n}: invalid or duplicate label"));
        }
        ids.push(id);
        labels.push(label);
    }
    Ok((ids, labels))
}

impl Spec<'_> {
    fn resolve(self, owner: &str) -> Result<ModOption, String> {
        if !valid_metadata_text(&self.label, 40) {
            return Err("label must be 1-40 trimmed printable ASCII characters".into());
        }
        if self
            .description
            .as_ref()
            .is_some_and(|s| !valid_metadata_text(s, 160))
        {
            return Err("description must be 1-160 trimmed printable ASCII characters".into());
        }
        if self.kind != "int" && (self.min.is_some() || self.max.is_some() || self.step.is_some()) {
            return Err("only int options accept min, max or step".into());
        }
        if self.kind != "enum" && self.choices.is_some() {
            return Err("only enum options accept choices".into());
        }
        let mut choice_labels = Vec::new();
        let (domain, default) = match self.kind.as_str() {
            "bool" => {
                let value = self
                    .default
                    .get()
                    .parse()
                    .map_err(|_| "default must be true or false")?;
                (Domain::Bool, Value::Bool(value))
            }
            "int" => {
                let domain = Domain::Int {
                    min: integer("min", self.min)?,
                    max: integer("max", self.max)?,
                    step: integer("step", self.step)?,
                };
                if !domain.valid() {
                    return Err("min to max must span 1-1000 whole steps with step > 0".into());
                }
                (domain, Value::Int(integer("default", Some(self.default))?))
            }
            "enum" => {
                let (ids, labels) = choices(self.choices.ok_or("missing choices")?)?;
                choice_labels = labels;
                let id = serde_json::from_str(self.default.get())
                    .map_err(|_| "default must be a choice id")?;
                (Domain::Enum(ids), Value::Enum(id))
            }
            _ => return Err("type must be bool, int or enum".into()),
        };
        if !domain.accepts(&default) {
            return Err("default is outside the declared range, step or choices".into());
        }
        Ok(ModOption {
            constraint: Constraint {
                mod_id: owner.into(),
                key: self.key,
                domain,
            },
            label: self.label,
            description: self.description,
            default,
            choice_labels,
        })
    }
}

pub(super) fn parse(raw: &RawValue, owner: &str) -> Result<Vec<ModOption>, String> {
    let items = list(raw, MAX_PER_MOD)?;
    if !items.is_empty() && !valid_mod_id(owner) {
        return Err("declare an id or use a name containing letters or digits".into());
    }
    let mut options: Vec<ModOption> = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        let n = i + 1;
        let spec: Spec = object(item.get().as_bytes()).map_err(|why| format!("#{n}: {why}"))?;
        if !valid_key(&spec.key) {
            return Err(format!("#{n}: invalid key, use [a-z][a-z0-9_]{{0,31}}"));
        }
        let source = format!("#{n} '{}'", spec.key);
        if options.iter().any(|o| o.constraint.key == spec.key) {
            return Err(format!("{source}: duplicate key"));
        }
        options.push(
            spec.resolve(owner)
                .map_err(|why| format!("{source}: {why}"))?,
        );
    }
    Ok(options)
}

pub(super) struct Definitions {
    pub(super) declarations: Vec<ModOption>,
    pub(super) constraints: Constraints,
    pub(super) defaults: ModOptions,
}

impl Definitions {
    pub(super) fn compose(packages: &[Arc<ModPackage>]) -> Result<Self, String> {
        let mut declarations = Vec::new();
        let mut owners = BTreeMap::new();
        for (i, package) in packages.iter().enumerate() {
            if package.options().is_empty() {
                continue;
            }
            // Legacy packages can share a fallback slug. An option owner's
            // slug must identify exactly one enabled archive, in either order.
            let owner = package.effective_id();
            if let Some((_, other)) = packages
                .iter()
                .enumerate()
                .find(|(j, p)| *j != i && p.is_shared_eligible() && p.effective_id() == owner)
            {
                return Err(format!(
                    "{} and {} share option owner '{owner}'. Give each a unique id.",
                    package.name(),
                    other.name()
                ));
            }
            for option in package.options() {
                let key = &option.constraint.key;
                if let Some(previous) = owners.insert(key, owner) {
                    return Err(format!(
                        "Duplicate option key '{key}' in '{previous}' and '{owner}'."
                    ));
                }
                if declarations.len() == MAX_OPTIONS {
                    return Err(format!(
                        "'{owner}' option '{key}' exceeds the limit of {MAX_OPTIONS} enabled options."
                    ));
                }
                declarations.push(option.clone());
            }
        }

        let mut canonical: Vec<_> = declarations.iter().collect();
        canonical.sort_unstable_by_key(|o| (&o.constraint.mod_id, &o.constraint.key));
        let constraints =
            Constraints::new(canonical.iter().map(|o| o.constraint.clone()).collect())?;
        let defaults = ModOptions::new(
            canonical
                .into_iter()
                .map(|o| Entry {
                    mod_id: o.constraint.mod_id.clone(),
                    key: o.constraint.key.clone(),
                    value: o.default.clone(),
                })
                .collect(),
        )?;
        constraints.validate(&defaults)?;
        Ok(Self {
            declarations,
            constraints,
            defaults,
        })
    }
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests;
