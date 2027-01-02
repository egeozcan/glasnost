//! Immutable setup inputs for mod scripts (#629). Presentation and manifest
//! order live outside the simulation. Network and saved inputs must already
//! be canonical, so no peer can silently repair an ambiguous setup.

use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;
use std::fmt;
use std::marker::PhantomData;

/// Maximum number of entries carried by a match.
pub const MAX_OPTIONS: usize = 32; // nocite: design: #629 wire and VM budget
/// Maximum number of declarations from one package.
pub const MAX_PER_MOD: usize = 16; // nocite: design: #629 package budget
/// Maximum number of IDs offered by an enum.
pub const MAX_CHOICES: usize = 16; // nocite: design: #629 wire and UI budget
const MAX_ID: usize = 48; // nocite: design: schema 1 package identifier
const MAX_KEY: usize = 32; // nocite: design: #629 option key and choice identifier
const MAX_INTERVALS: i64 = 1000; // nocite: design: #629 stepper range

fn slug(s: &str, max: usize) -> bool {
    let b = s.as_bytes();
    (1..=max).contains(&b.len())
        && (b[0].is_ascii_lowercase() || b[0].is_ascii_digit())
        && b.iter()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || b"._-".contains(c))
}

/// Whether a package's effective identifier can own an option.
pub fn valid_mod_id(s: &str) -> bool {
    slug(s, MAX_ID)
}

/// Whether a string is a selectable enum ID.
pub fn valid_choice_id(s: &str) -> bool {
    slug(s, MAX_KEY)
}

/// Whether a key belongs to the flat script option namespace.
pub fn valid_key(s: &str) -> bool {
    slug(s, MAX_KEY) && s.as_bytes()[0].is_ascii_lowercase() && !s.contains(['.', '-'])
}

// Keep postcard size hints out of allocation decisions, including for
// standalone snapshots. JSON readers may also supply escaped text.
fn identifier<'de, D: Deserializer<'de>>(d: D) -> Result<String, D::Error> {
    struct Id;
    impl Visitor<'_> for Id {
        type Value = String;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            f.write_str("a bounded option identifier")
        }
        fn visit_str<E: de::Error>(self, s: &str) -> Result<String, E> {
            if valid_mod_id(s) {
                Ok(s.to_owned())
            } else {
                Err(E::custom("invalid option identifier"))
            }
        }
    }
    d.deserialize_str(Id)
}

fn bounded<'de, D: Deserializer<'de>, T: Deserialize<'de>, const MAX: usize>(
    d: D,
) -> Result<Vec<T>, D::Error> {
    struct List<T, const MAX: usize>(PhantomData<T>);
    impl<'de, T: Deserialize<'de>, const MAX: usize> Visitor<'de> for List<T, MAX> {
        type Value = Vec<T>;
        fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(f, "at most {MAX} items")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<T>, A::Error> {
            if seq.size_hint().is_some_and(|len| len > MAX) {
                return Err(de::Error::custom("too many option items"));
            }
            let mut out = Vec::new();
            while let Some(item) = seq.next_element()? {
                if out.len() == MAX {
                    return Err(de::Error::custom("too many option items"));
                }
                out.push(item);
            }
            Ok(out)
        }
    }
    d.deserialize_seq(List::<T, MAX>(PhantomData))
}

fn choices<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(transparent)]
    struct Id(#[serde(deserialize_with = "identifier")] String);
    Ok(bounded::<_, Id, MAX_CHOICES>(d)?
        .into_iter()
        .map(|id| id.0)
        .collect())
}

/// A choice in the match journal. Enum IDs are independent of labels.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Value {
    /// Toggle.
    Bool(bool),
    /// Signed stepper value.
    Int(i32),
    /// Stable choice ID.
    Enum(#[serde(deserialize_with = "identifier")] String),
}

impl Value {
    fn valid(&self) -> bool {
        !matches!(self, Self::Enum(s) if !valid_choice_id(s))
    }
}

/// Constraints supplied at room creation and verified against the actual ZIPs by players.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub enum Domain {
    /// A toggle.
    Bool,
    /// Inclusive arithmetic progression.
    Int {
        /// First selectable value.
        min: i32,
        /// Last selectable value.
        max: i32,
        /// Positive spacing.
        step: i32,
    },
    /// IDs in the author's display order.
    Enum(#[serde(deserialize_with = "choices")] Vec<String>),
}
impl Domain {
    /// Check bounds and uniqueness independently of a selected value.
    pub fn valid(&self) -> bool {
        match self {
            Self::Bool => true,
            Self::Int { min, max, step } => {
                let span = i64::from(*max) - i64::from(*min);
                let step = i64::from(*step);
                step > 0 && span > 0 && span % step == 0 && span / step <= MAX_INTERVALS
            }
            // nocite: design: #629 enum requires two distinct choices
            Self::Enum(ids) => {
                (2..=MAX_CHOICES).contains(&ids.len())
                    && ids
                        .iter()
                        .enumerate()
                        .all(|(i, id)| valid_choice_id(id) && !ids[..i].contains(id))
            }
        }
    }
    /// Exact variant and domain membership, without coercion.
    pub fn accepts(&self, value: &Value) -> bool {
        match (self, value) {
            (Self::Bool, Value::Bool(_)) => true,
            (Self::Int { min, max, step }, Value::Int(n)) => {
                *step > 0
                    && min <= n
                    && n <= max
                    && (i64::from(*n) - i64::from(*min)) % i64::from(*step) == 0
            }
            (Self::Enum(ids), Value::Enum(id)) => ids.contains(id),
            _ => false,
        }
    }
}

/// One resolved match input.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Entry {
    /// Effective package ID.
    #[serde(deserialize_with = "identifier")]
    pub mod_id: String,
    /// Unique Lua lookup key.
    #[serde(deserialize_with = "identifier")]
    pub key: String,
    /// Selected value, including defaults.
    pub value: Value,
}

/// Authoritative constraint for one match input.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Constraint {
    /// Effective package ID.
    #[serde(deserialize_with = "identifier")]
    pub mod_id: String,
    /// Unique Lua lookup key.
    #[serde(deserialize_with = "identifier")]
    pub key: String,
    /// Permitted typed values.
    pub domain: Domain,
}

fn check<'a>(rows: impl Iterator<Item = (&'a str, &'a str, bool)>) -> Result<(), String> {
    let mut keys = BTreeSet::new();
    let mut previous = None;
    let mut count = 0;
    for (owner, key, valid) in rows {
        if !valid_mod_id(owner) || !valid_key(key) || !valid {
            return Err("Invalid mod option identifier, domain or value.".into());
        }
        if previous.is_some_and(|p| p >= (owner, key)) || !keys.insert(key) {
            return Err("Duplicate or unordered mod options.".into());
        }
        if previous.is_none_or(|(id, _)| id != owner) {
            count = 0;
        }
        count += 1;
        if count > MAX_PER_MOD || keys.len() > MAX_OPTIONS {
            return Err("Too many mod options.".into());
        }
        previous = Some((owner, key));
    }
    Ok(())
}

macro_rules! collection {
    ($name:ident,$item:ty,$field:ident,$doc:literal) => {
        #[doc=$doc]
        #[derive(Clone, Debug, Default, PartialEq, Eq, Serialize)]
        #[serde(transparent)]
        pub struct $name(Vec<$item>);
        impl $name {
            /// Require a unique flat namespace, sorted by package ID and then key.
            pub fn new(rows: Vec<$item>) -> Result<Self, String> {
                check(
                    rows.iter()
                        .map(|e| (e.mod_id.as_str(), e.key.as_str(), e.$field.valid())),
                )?;
                Ok(Self(rows))
            }
            /// Canonical ordered entries.
            pub fn as_slice(&self) -> &[$item] {
                &self.0
            }
            /// Whether this match has no mod options.
            pub fn is_empty(&self) -> bool {
                self.0.is_empty()
            }
            /// Number of entries.
            pub fn len(&self) -> usize {
                self.0.len()
            }
        }
        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
                Self::new(bounded::<_, $item, MAX_OPTIONS>(d)?).map_err(de::Error::custom)
            }
        }
    };
}
collection!(
    ModOptions,
    Entry,
    value,
    "Canonical, typed mod inputs to a match."
);
collection!(
    Constraints,
    Constraint,
    domain,
    "Canonical option domains for one composed mod set."
);

impl ModOptions {
    /// Stable binding, independent of host integer size, labels and user interface order.
    // nocite: design: SHA-256 digest width in bytes
    pub fn digest(&self) -> [u8; 32] {
        let mut h = Sha256::new();
        h.update(b"glasnost mod options v1\0");
        h.update(postcard::to_allocvec(self).expect("option entries serialize"));
        h.finalize().into()
    }
    /// Change one existing value. The caller must also check its declared domain.
    pub fn set(&mut self, mod_id: &str, key: &str, value: Value) -> Result<(), String> {
        let row = self
            .0
            .iter_mut()
            .find(|e| e.mod_id == mod_id && e.key == key)
            .ok_or("Unknown mod option.")?;
        if !value.valid() || std::mem::discriminant(&row.value) != std::mem::discriminant(&value) {
            return Err("Invalid mod option value.".into());
        }
        row.value = value;
        Ok(())
    }
}
impl Constraints {
    /// Every declaration must have one matching value and there may be no extras.
    pub fn validate(&self, values: &ModOptions) -> Result<(), String> {
        if self.len() != values.len() {
            return Err("Mod option count differs from the active mods.".into());
        }
        for (c, v) in self.0.iter().zip(values.as_slice()) {
            if c.mod_id != v.mod_id || c.key != v.key || !c.domain.accepts(&v.value) {
                return Err(format!(
                    "Invalid or missing mod option {} / {}.",
                    c.mod_id, c.key
                ));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn typed_agreement_and_bounded_decode() {
        let row = Entry {
            mod_id: "wave".into(),
            key: "count".into(),
            value: Value::Int(-1),
        };
        let other = Entry {
            mod_id: "x".into(),
            ..row.clone()
        };
        assert!(ModOptions::new(vec![row.clone(), other]).is_err());
        let mut values = ModOptions::new(vec![row.clone()]).unwrap();
        let constraints = Constraints::new(vec![Constraint {
            mod_id: row.mod_id,
            key: row.key,
            domain: Domain::Int {
                min: i32::MIN,
                max: i32::MAX - 1,
                step: i32::MAX,
            },
        }])
        .unwrap();
        constraints.validate(&values).unwrap();
        let id = values.digest();
        assert!(values.set("wave", "count", Value::Bool(false)).is_err());
        values.set("wave", "count", Value::Int(0)).unwrap();
        assert!(constraints.validate(&values).is_err());
        assert_ne!(id, values.digest());
        let bytes = postcard::to_allocvec(&values).unwrap();
        assert_eq!(postcard::from_bytes::<ModOptions>(&bytes).unwrap(), values);
        let mut bad = bytes;
        bad[0] = u8::MAX;
        assert!(postcard::from_bytes::<ModOptions>(&bad).is_err());
        assert!(postcard::from_bytes::<Constraints>(&bad).is_err());
    }
}
