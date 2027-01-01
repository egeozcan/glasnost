//! Display texts from the string table (S-0004 claim 17): a label's
//! lookup, its matching, the space normalisation of the entry's text and
//! the display-name label of a type.
//!
//! The string table is the install's `ra2md.csf` (S-0015 claim 1), read
//! at run time ([`read`]) by [`StringTable::from_bytes`] in the layout of
//! S-0015 claims 2 to 4. The interface resolves every label through
//! [`resolve`]: the entry's text, the missing-label placeholder of S-0015
//! claim 8 for a label no entry matches, and our stand-in only when no
//! table could be read.

use std::collections::BTreeMap;
use std::fmt;

use glasnost_convert::kinds::Kind;
use glasnost_fmt::csf::StringFile;
use glasnost_ini::value;
use glasnost_ui::setup::SetupRules;
use glasnost_vfs::Vfs;
use serde::de::{self, Deserializer, MapAccess, Visitor};

/// Maximum size in bytes of a mod's `strings.json` file (256 KiB).
pub const MAX_BYTES: usize = 256 * 1024;
/// Maximum total string override entries allowed in a single mod package.
pub const MAX_ENTRIES: usize = 2048;
/// Maximum total string override entries allowed across combined active mods.
pub const MAX_COMBINED_ENTRIES: usize = 4096;
/// Maximum key length in bytes for entries in `strings.json`.
pub const MAX_KEY_BYTES: usize = 96;
/// Maximum value length in bytes for entries in `strings.json`.
pub const MAX_VALUE_BYTES: usize = 256;

/// Validated presentation-only string overrides supplied by mods.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModStrings {
    /// CSF label overrides keyed by ASCII-lowercased label -> UTF-16 text units.
    pub labels: BTreeMap<Vec<u8>, Vec<u16>>,
    /// Bare unit/type display-name overrides keyed by ASCII-lowercased raw ID -> UTF-16 text units.
    pub units: BTreeMap<Vec<u8>, Vec<u16>>,
    /// Kind-qualified unit/type display-name overrides keyed by `(kind_prefix, ASCII-lowercased ID)` -> UTF-16 text units.
    pub qualified_units: BTreeMap<(&'static str, Vec<u8>), Vec<u16>>,
    /// Country display-name overrides keyed by ASCII-lowercased rule ID -> UTF-8 label.
    pub countries: BTreeMap<String, String>,
}

const VALID_UNIT_PREFIXES: [&str; 8] = [
    "building",
    "infantry",
    "vehicle",
    "aircraft",
    "superweapon",
    "terrain",
    "tiberium",
    "overlay",
];

fn unit_kind_prefix(kind: Kind) -> Option<&'static str> {
    Some(match kind {
        Kind::Buildings => "building",
        Kind::Infantry => "infantry",
        Kind::Vehicles => "vehicle",
        Kind::Aircraft => "aircraft",
        Kind::Superweapons => "superweapon",
        Kind::TerrainObjects => "terrain",
        Kind::Tiberiums => "tiberium",
        Kind::Overlays => "overlay",
        _ => return None,
    })
}

fn validate_key(key: &str, section: &str) -> Result<(), String> {
    let bytes = key.as_bytes();
    if bytes.is_empty() || bytes.len() > MAX_KEY_BYTES {
        return Err(format!(
            "{section}: key length must be 1-{MAX_KEY_BYTES} bytes"
        ));
    }
    if bytes[0] == b' '
        || bytes[bytes.len() - 1] == b' '
        || !bytes.iter().all(|b| (0x20..=0x7E).contains(b))
    {
        return Err(format!(
            "{section}: keys must be trimmed printable ASCII without control characters"
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum UnitKey {
    Bare(Vec<u8>),
    Qualified(&'static str, Vec<u8>),
}

fn parse_unit_key(key: &str) -> Result<UnitKey, String> {
    validate_key(key, "units")?;
    if let Some((prefix, id)) = key.split_once(':') {
        let Some(&canon) = VALID_UNIT_PREFIXES
            .iter()
            .find(|p| p.eq_ignore_ascii_case(prefix))
        else {
            return Err(
                "units: unknown kind prefix (use building, infantry, vehicle, aircraft, superweapon, terrain, tiberium or overlay)"
                    .into(),
            );
        };
        if id.is_empty() || id.starts_with(' ') || id.ends_with(' ') {
            return Err("units: kind-qualified key must have a valid id after ':'".into());
        }
        Ok(UnitKey::Qualified(canon, folded(id.as_bytes())))
    } else {
        Ok(UnitKey::Bare(folded(key.as_bytes())))
    }
}

fn validate_value(value: &str, section: &str, allow_newline: bool) -> Result<(), String> {
    if value.is_empty() || value.len() > MAX_VALUE_BYTES {
        return Err(format!(
            "{section}: value length must be 1-{MAX_VALUE_BYTES} UTF-8 bytes"
        ));
    }
    if value.trim().is_empty() {
        return Err(format!("{section}: values must not be whitespace-only"));
    }
    if value
        .chars()
        .any(|c| c.is_control() && !(allow_newline && c == '\n'))
    {
        return Err(format!(
            "{section}: values must not contain control characters"
        ));
    }
    Ok(())
}

struct StrictStringMap<'a> {
    section: &'static str,
    units: bool,
    allow_newline: bool,
    total: &'a mut usize,
}

impl<'de> de::DeserializeSeed<'de> for StrictStringMap<'_> {
    type Value = BTreeMap<String, String>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for StrictStringMap<'_> {
    type Value = BTreeMap<String, String>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a JSON object mapping strings to strings")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        #[derive(PartialEq, Eq, PartialOrd, Ord)]
        enum SeenKey {
            Plain(Vec<u8>),
            Unit(UnitKey),
        }
        let mut out = BTreeMap::new();
        let mut seen_folded = std::collections::BTreeSet::new();
        while let Some((raw_key, val)) = map.next_entry::<String, String>()? {
            *self.total += 1;
            if *self.total > MAX_ENTRIES {
                return Err(de::Error::custom(format!(
                    "use at most {MAX_ENTRIES} string entries per mod"
                )));
            }
            let folded_key = if self.units {
                SeenKey::Unit(parse_unit_key(&raw_key).map_err(de::Error::custom)?)
            } else {
                validate_key(&raw_key, self.section).map_err(de::Error::custom)?;
                SeenKey::Plain(folded(raw_key.as_bytes()))
            };
            validate_value(&val, self.section, self.allow_newline).map_err(de::Error::custom)?;
            if !seen_folded.insert(folded_key) {
                return Err(de::Error::custom(format!(
                    "{}: duplicate key (case-insensitive)",
                    self.section
                )));
            }
            out.insert(raw_key, val);
        }
        Ok(out)
    }
}

struct RawModStrings {
    schema: u32,
    labels: BTreeMap<String, String>,
    units: BTreeMap<String, String>,
    countries: BTreeMap<String, String>,
}

struct RawModStringsVisitor;

impl<'de> Visitor<'de> for RawModStringsVisitor {
    type Value = RawModStrings;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a strings.json object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut schema = None;
        let mut labels = None;
        let mut units = None;
        let mut countries = None;
        let mut total = 0usize;
        while let Some(key) = map.next_key::<String>()? {
            match key.as_str() {
                "schema" => {
                    if schema.is_some() {
                        return Err(de::Error::duplicate_field("schema"));
                    }
                    schema = Some(map.next_value::<u32>()?);
                }
                "labels" => {
                    if labels.is_some() {
                        return Err(de::Error::duplicate_field("labels"));
                    }
                    labels = Some(map.next_value_seed(StrictStringMap {
                        section: "labels",
                        units: false,
                        allow_newline: true,
                        total: &mut total,
                    })?);
                }
                "units" => {
                    if units.is_some() {
                        return Err(de::Error::duplicate_field("units"));
                    }
                    units = Some(map.next_value_seed(StrictStringMap {
                        section: "units",
                        units: true,
                        allow_newline: false,
                        total: &mut total,
                    })?);
                }
                "countries" => {
                    if countries.is_some() {
                        return Err(de::Error::duplicate_field("countries"));
                    }
                    countries = Some(map.next_value_seed(StrictStringMap {
                        section: "countries",
                        units: false,
                        allow_newline: false,
                        total: &mut total,
                    })?);
                }
                _ => {
                    return Err(de::Error::custom(
                        "unknown field (expected schema, labels, units or countries)",
                    ));
                }
            }
        }
        let schema = schema.ok_or_else(|| de::Error::missing_field("schema"))?;
        Ok(RawModStrings {
            schema,
            labels: labels.unwrap_or_default(),
            units: units.unwrap_or_default(),
            countries: countries.unwrap_or_default(),
        })
    }
}

impl ModStrings {
    /// Parse and strictly validate a `strings.json` payload.
    pub fn parse(bytes: &[u8]) -> Result<Self, String> {
        if bytes.len() > MAX_BYTES {
            return Err(format!("exceeds {MAX_BYTES} bytes"));
        }
        if !bytes.trim_ascii_start().starts_with(b"{") {
            return Err("expected a JSON object".into());
        }
        let mut de = serde_json::Deserializer::from_slice(bytes);
        let raw = de
            .deserialize_map(RawModStringsVisitor)
            .map_err(|e| format!("line {}, column {}: {e}", e.line(), e.column()))?;
        de.end()
            .map_err(|e| format!("line {}, column {}: {e}", e.line(), e.column()))?;
        if raw.schema != 1 {
            return Err("expected schema 1".into());
        }
        let total = raw.labels.len() + raw.units.len() + raw.countries.len();
        if total == 0 {
            return Err("declare at least one entry in labels, units or countries".into());
        }
        if total > MAX_ENTRIES {
            return Err(format!("use at most {MAX_ENTRIES} string entries per mod"));
        }
        let mut out = Self::default();
        for (k, v) in raw.labels {
            out.labels
                .insert(folded(k.as_bytes()), v.encode_utf16().collect());
        }
        for (k, v) in raw.units {
            match parse_unit_key(&k)? {
                UnitKey::Bare(id) => {
                    out.units.insert(id, v.encode_utf16().collect());
                }
                UnitKey::Qualified(prefix, id) => {
                    out.qualified_units
                        .insert((prefix, id), v.encode_utf16().collect());
                }
            }
        }
        for (k, v) in raw.countries {
            out.countries.insert(k.to_ascii_lowercase(), v);
        }
        Ok(out)
    }

    /// Total number of override entries across `labels`, `units`, `qualified_units` and `countries`.
    pub fn len(&self) -> usize {
        self.labels.len() + self.units.len() + self.qualified_units.len() + self.countries.len()
    }

    /// Whether no override entries are present.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Layer a later mod's overrides on top of `self`. Matching keys are overwritten.
    pub fn merge_from(&mut self, later: &Self) {
        for (k, v) in &later.labels {
            self.labels.insert(k.clone(), v.clone());
        }
        for (k, v) in &later.units {
            self.units.insert(k.clone(), v.clone());
        }
        for (k, v) in &later.qualified_units {
            self.qualified_units.insert(k.clone(), v.clone());
        }
        for (k, v) in &later.countries {
            self.countries.insert(k.clone(), v.clone());
        }
    }

    /// Look up a country's display name override by raw rule ID (ASCII case-insensitive).
    pub fn find_country(&self, raw_id: &str) -> Option<&str> {
        self.countries
            .get(&raw_id.to_ascii_lowercase())
            .map(String::as_str)
    }
}

/// Populate `setup.country_names` from active mod string overrides, or clear it when none apply.
pub fn apply_country_names(setup: &mut SetupRules, strings: Option<&ModStrings>) {
    setup.country_names = match strings.filter(|s| !s.countries.is_empty()) {
        Some(s) => setup
            .countries
            .iter()
            .map(|id| s.find_country(id).unwrap_or(id).to_owned())
            .collect(),
        None => Vec::new(),
    };
}

/// The string table file (S-0015 claim 1), resolved as S-0005 claim 9 gives.
pub const FILE: &str = "ra2md.csf"; // spec: S-0015 claim 1 (the program reads one string table, ra2md.csf; ra2.csf is never read)
/// The missing-label placeholder's marker word.
const MARKER: &str = "MISSING"; // spec: S-0015 Constants (marker word MISSING) and claim 8
/// The apostrophe text unit.
const APOSTROPHE: u16 = 39; // spec: S-0015 claim 8 (an apostrophe, text unit 39)
/// An entry label of this many bytes or more matches no lookup.
const LONGEST_MATCH: usize = 31; // spec: S-0015 Constants (longest label that a lookup can match: 31 bytes) and claim 5

/// The byte limit of a display-name label (S-0003 claim 1 text value).
// spec: S-0004 claim 17 (the label is read as a text value with a 31-byte limit)
pub const LABEL_LIMIT: usize = 31;

/// The line feed text unit.
const LF: u16 = 0x0a;
/// The tab text unit.
const TAB: u16 = 0x09;
/// The space text unit.
const SPACE: u16 = 0x20;

/// A string table: its entries in file order, found by label.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StringTable {
    /// Entry labels as stored and their texts, in file order.
    entries: Vec<(Vec<u8>, Vec<u16>)>,
    /// Entry by its label with A to Z folded: the first in file order.
    by_label: BTreeMap<Vec<u8>, usize>,
    /// Optional presentation-only overrides supplied by active mods.
    overrides: Option<ModStrings>,
    /// Whether this table was loaded from a base CSF string table.
    has_base: bool,
    /// The importer's warnings: entry labels that differ only in case.
    pub warnings: Vec<String>,
}

/// What a lookup finds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Found {
    /// The matching entry's text, its spaces normalised.
    Text(Vec<u16>),
    /// No entry matches: the placeholder shows ([`placeholder`]).
    Missing,
}

/// A label with the letters A to Z folded to a to z, every other byte
/// kept.
fn folded(label: &[u8]) -> Vec<u8> {
    // spec: S-0004 claim 17 (Matching: same length and bytes, the letters A to Z counting as equal to a to z; every other byte must be equal, spaces included)
    label.iter().map(u8::to_ascii_lowercase).collect()
}

impl StringTable {
    /// A table from its entries in file order: each entry label as the
    /// file stores it and its decoded text. Of two entry labels that differ
    /// only in letter case the first is found, and the importer warns,
    /// naming both.
    pub fn new(entries: Vec<(Vec<u8>, Vec<u16>)>) -> Self {
        let mut by_label = BTreeMap::new();
        let mut warnings = Vec::new();
        for (i, (label, _)) in entries.iter().enumerate() {
            if label.len() > LONGEST_MATCH {
                // spec: S-0015 claim 5 (an entry label of 32 bytes or more matches no lookup, and the importer warns)
                warnings.push(format!(
                    "string table: the entry label {:?} has {} bytes and matches no lookup",
                    String::from_utf8_lossy(label),
                    label.len()
                ));
                continue;
            }
            match by_label.entry(folded(label)) {
                std::collections::btree_map::Entry::Vacant(v) => {
                    v.insert(i);
                }
                std::collections::btree_map::Entry::Occupied(o) => {
                    // spec: S-0004 Edge cases (two entries whose labels differ only in letter case, departure, no switch: the first in the file, and the importer warns, naming both labels)
                    let first = &entries[*o.get()].0;
                    warnings.push(format!(
                        "string table: the entry labels {:?} and {:?} differ only in letter case; {:?} is used",
                        String::from_utf8_lossy(first),
                        String::from_utf8_lossy(label),
                        String::from_utf8_lossy(first),
                    ));
                }
            }
        }
        Self {
            entries,
            by_label,
            overrides: None,
            has_base: true,
            warnings,
        }
    }

    /// Clone this string table with active mod string overrides layered on top.
    /// Existing `self` is left unchanged.
    pub fn with_overrides(&self, overrides: &ModStrings) -> Self {
        let mut copy = self.clone();
        match &mut copy.overrides {
            Some(existing) => existing.merge_from(overrides),
            None => copy.overrides = Some(overrides.clone()),
        }
        copy
    }

    /// Construct a string table containing only mod string overrides (for when
    /// the base installation has no `.csf` file).
    pub fn from_overrides(overrides: &ModStrings) -> Self {
        Self {
            entries: Vec::new(),
            by_label: BTreeMap::new(),
            overrides: Some(overrides.clone()),
            has_base: false,
            warnings: Vec::new(),
        }
    }

    /// Whether this table is backed by a base CSF string table.
    pub fn has_base(&self) -> bool {
        self.has_base
    }

    /// A table from the bytes of the string table file (S-0015). `Err` is
    /// a header that fails claim 2's checks.
    pub fn from_bytes(data: &[u8]) -> Result<Self, String> {
        // spec: S-0015 claims 2 to 9 (the layout, the decoding, the first text of each entry, an empty text for an entry with none, the reading stopped by damage)
        let file = StringFile::read(data).map_err(|e| e.to_string())?;
        let mut t = Self::new(file.entries);
        t.warnings.splice(0..0, file.warnings);
        Ok(t)
    }

    /// The entry labels as stored, in file order.
    pub fn labels(&self) -> impl Iterator<Item = &[u8]> {
        self.entries.iter().map(|(l, _)| l.as_slice())
    }

    /// The number of base CSF entries in the table (excluding mod overrides).
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether the table has no base CSF entries (ignoring mod overrides).
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Looks `label` up: mod overrides first (without the 31-byte CSF limit),
    /// then the text of the CSF entry it matches, normalised, or
    /// [`Found::Missing`].
    pub fn find(&self, label: &[u8]) -> Found {
        // spec: S-0004 claim 17 (Every lookup: the matching, the placeholder and the normalisation hold for every lookup of a label)
        let key = folded(label);
        if let Some(ov) = &self.overrides
            && let Some(text) = ov.labels.get(&key)
        {
            return Found::Text(normalised(text));
        }
        match self.by_label.get(&key) {
            Some(&i) => Found::Text(normalised(&self.entries[i].1)),
            None => Found::Missing,
        }
    }

    /// Look up a unit/type display-name override, checking kind-qualified
    /// `"<kind>:<id>"` before bare `"<id>"` (ASCII case-folded).
    pub fn find_unit(&self, kind: Kind, raw_id: &str) -> Option<&[u16]> {
        let ov = self.overrides.as_ref()?;
        let lower_id = folded(raw_id.as_bytes());
        let lower_id = if let Some(prefix) = unit_kind_prefix(kind) {
            let key = (prefix, lower_id);
            if let Some(text) = ov.qualified_units.get(&key) {
                return Some(text.as_slice());
            }
            key.1
        } else {
            lower_id
        };
        ov.units.get(&lower_id).map(Vec::as_slice)
    }

    /// Look up a country display-name override by raw rule ID.
    pub fn find_country(&self, raw_id: &str) -> Option<&str> {
        self.overrides.as_ref()?.find_country(raw_id)
    }
}

/// An entry's text with its spaces normalised: spaces at the start and
/// right after a line feed or a tab dropped, a run of spaces made one, a
/// space right before a line feed or a tab or at the end dropped. Every
/// other text unit is kept, a carriage return counting as an ordinary one.
pub fn normalised(text: &[u16]) -> Vec<u16> {
    // spec: S-0004 claim 17 (The entry's text: the space rules; a carriage return is an ordinary character for them; nothing is cut)
    let mut out: Vec<u16> = Vec::with_capacity(text.len());
    for &c in text {
        if c == SPACE {
            let after_break = out.last().is_none_or(|&p| p == LF || p == TAB);
            if after_break || out.last() == Some(&SPACE) {
                continue;
            }
        } else if (c == LF || c == TAB) && out.last() == Some(&SPACE) {
            out.pop();
        }
        out.push(c);
    }
    if out.last() == Some(&SPACE) {
        out.pop();
    }
    out
}

/// A type's display-name label from the value its display-name key holds
/// in force (the last layer's non-empty value, `None` without one): the
/// value cut to 31 bytes as a text value. `None` is no label.
pub fn label(stored: Option<&[u8]>) -> Option<&[u8]> {
    // spec: S-0004 claim 17 (Reading the label: a text value with a 31-byte limit; an absent key or an empty value keeps the label in force; a type starts with no label; a label spelled none is looked up like any other)
    stored
        .map(|v| value::text(v, LABEL_LIMIT))
        .filter(|l| !l.is_empty())
}

/// The text a missing label shows: the marker word, a colon, an apostrophe,
/// the requested label with each byte as the text unit of the same value,
/// and an apostrophe. Spaces are kept, no normalisation.
pub fn placeholder(label: &[u8]) -> Vec<u16> {
    // spec: S-0015 claim 8 (the marker word, a colon, an apostrophe, the requested label's bytes as text units of the same value, an apostrophe; no space normalisation)
    let mut out: Vec<u16> = MARKER.encode_utf16().collect();
    out.push(u16::from(b':'));
    out.push(APOSTROPHE);
    out.extend(label.iter().map(|&b| u16::from(b)));
    out.push(APOSTROPHE);
    out
}

/// The text a label shows, as text units: the table's entry, the
/// placeholder for a label the table lacks, and, while no table is read
/// (a table that cannot be read), our stand-in `stand_in`. No label gives
/// empty text.
pub fn resolve(table: Option<&StringTable>, label: Option<&[u8]>, stand_in: &str) -> Vec<u16> {
    // spec: S-0004 claim 17 (Resolving it: empty text when the type has no label, never its type name)
    let Some(label) = label else {
        return Vec::new();
    };
    match table {
        Some(t) => match t.find(label) {
            Found::Text(text) => text,
            // spec: S-0015 claim 8 (no entry matches a base table: the placeholder)
            Found::Missing if t.has_base() => placeholder(label),
            // design: S-0015 claim 1 (without a base table, show our stand-in even when mod overrides exist)
            Found::Missing => stand_in.encode_utf16().collect(),
        },
        // design: S-0015 claim 1 (the program refuses to start without a table, so only a game built without an install, as in tests, has none: it shows our stand-in)
        None => stand_in.encode_utf16().collect(),
    }
}

/// Reads the install's string table: `ra2md.csf` resolved as S-0005
/// claim 9 gives while only the two language archives are mounted. `Err`
/// is a diagnostic naming the file and the reason; the table's importer
/// warnings are `StringTable::warnings`.
pub async fn read(vfs: &Vfs) -> Result<StringTable, String> {
    // spec: S-0015 claims 1 and 2 (one table, ra2md.csf, resolved while only the two language archives are mounted; a missing file or a header that fails the checks is a table that cannot be resolved, S-0005 claim 16, which in our session is a diagnostic and the stand-in names)
    let Some(r) = vfs.resolve_language_only(FILE) else {
        return Err(format!("{FILE}: the string table is missing"));
    };
    let bytes = vfs
        .read_resolved(&r)
        .await
        .map_err(|_| format!("{FILE}: the string table cannot be read"))?;
    StringTable::from_bytes(&bytes)
        .map_err(|e| format!("{FILE}: the string table is rejected: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_fmt::csf::{Csf, CsfLabel, CsfString};

    fn u(s: &str) -> Vec<u16> {
        s.encode_utf16().collect()
    }

    /// A synthetic table written and parsed as a CSF file.
    fn table(entries: &[(&str, &[&str])]) -> StringTable {
        let csf = Csf {
            version: 3,
            language: 0,
            unused: 0,
            labels: entries
                .iter()
                .map(|(name, strings)| CsfLabel {
                    name: name.as_bytes().to_vec(),
                    strings: strings
                        .iter()
                        .map(|s| CsfString {
                            units: u(s),
                            extra: None,
                        })
                        .collect(),
                })
                .collect(),
        };
        StringTable::from_bytes(&csf.write()).unwrap()
    }

    /// spec: S-0004 claim 17 (Matching: the letters A to Z equal a to z, every other byte equal,
    /// the same length; leading and trailing spaces of an entry label are significant; a label
    /// spelled none is looked up like any other) and Edge cases (a case-only duplicate: the first
    /// in the file, with a warning naming both)
    #[test]
    fn claim_17_matching() {
        let t = table(&[
            ("Name:Probe", &["one"]),
            ("NAME:PROBE", &["two"]),
            ("Tail ", &["tail"]),
            ("none", &["nothing"]),
            ("Ä:x", &["umlaut"]),
            ("[x", &["bracket"]),
        ]);
        assert_eq!(t.find(b"name:probe"), Found::Text(u("one")));
        assert_eq!(
            t.find(b"NAME:PROBE"),
            Found::Text(u("one")),
            "the first wins"
        );
        assert_eq!(t.warnings.len(), 1);
        assert!(t.warnings[0].contains("Name:Probe") && t.warnings[0].contains("NAME:PROBE"));
        assert_eq!(t.find(b"Tail"), Found::Missing, "the trailing space counts");
        assert_eq!(t.find(b"tail "), Found::Text(u("tail")));
        assert_eq!(t.find(b" Name:Probe"), Found::Missing);
        assert_eq!(t.find(b"Name:Prob"), Found::Missing, "same length");
        assert_eq!(t.find(b"NONE"), Found::Text(u("nothing")));
        assert_eq!(t.find("ä:x".as_bytes()), Found::Missing, "only A to Z fold");
        assert_eq!(t.find(b"{x"), Found::Missing, "[ is not {{");
        assert_eq!(t.len(), 6);
    }

    /// spec: S-0004 claim 17 (The entry's text: leading spaces and spaces after a line feed or a
    /// tab dropped, runs made one, a space before a line feed, a tab or the end dropped; a
    /// carriage return is ordinary; other control characters kept; nothing cut)
    #[test]
    fn claim_17_normalisation() {
        let n = |s: &str| String::from_utf16(&normalised(&u(s))).unwrap();
        assert_eq!(n("  a   b  "), "a b");
        assert_eq!(n("a \n  b"), "a\nb");
        assert_eq!(n("a \t b"), "a\tb");
        assert_eq!(n("a \r b"), "a \r b", "a carriage return is ordinary");
        assert_eq!(n("a  \r  b"), "a \r b");
        assert_eq!(n("\u{1} x\u{7}"), "\u{1} x\u{7}");
        assert_eq!(n("   "), "");
        assert_eq!(n("\n \n"), "\n\n");
        let long: String = "x".repeat(400);
        assert_eq!(n(&long).len(), 400, "the lookup cuts nothing");
        let t = table(&[("L", &["  two  words "])]);
        assert_eq!(t.find(b"l"), Found::Text(u("two words")));
    }

    /// spec: S-0015 claim 8 (the placeholder: marker word, colon, apostrophe, the label's bytes as
    /// units of the same value with spaces kept, apostrophe), claim 5 (an entry label of 32 bytes
    /// or more matches nothing and warns), claim 6 (an entry with no texts gives empty text, not
    /// the placeholder) and claims 2 and 9 (the file's reading)
    #[test]
    fn s0015_placeholder_and_reading() {
        assert_eq!(placeholder(b"A  b"), u("MISSING:'A  b'"));
        assert_eq!(placeholder(&[0xE9]), {
            let mut v = u("MISSING:'");
            v.push(0xE9);
            v.push(39);
            v
        });
        let long = "L".repeat(32);
        let ok = "L".repeat(31);
        let t = table(&[
            (&long, &["x"]),
            (&ok, &["y"]),
            ("Cut\0tail", &["z"]),
            ("E", &[]),
        ]);
        assert_eq!(t.find(long.as_bytes()), Found::Missing);
        assert_eq!(t.find(ok.as_bytes()), Found::Text(u("y")));
        assert_eq!(
            t.find(b"cut"),
            Found::Text(u("z")),
            "cut before a zero byte"
        );
        assert_eq!(t.find(b"E"), Found::Text(Vec::new()), "present, no texts");
        assert!(t.warnings.iter().any(|w| w.contains("32 bytes")));
        assert!(StringTable::from_bytes(b"not a table at all, but long enough").is_err());
        assert!(StringTable::from_bytes(&[]).is_err());
        // A damaged tail keeps the entries before it and warns.
        let mut bytes = Csf {
            version: 3,
            language: 0,
            unused: 0,
            labels: ["A", "B"]
                .iter()
                .map(|n| CsfLabel {
                    name: n.as_bytes().to_vec(),
                    strings: vec![CsfString {
                        units: u(n),
                        extra: None,
                    }],
                })
                .collect(),
        }
        .write();
        let n = bytes.len();
        bytes.truncate(n - 1);
        let t = StringTable::from_bytes(&bytes).unwrap();
        assert_eq!(t.find(b"A"), Found::Text(u("A")));
        assert_eq!(t.find(b"B"), Found::Missing);
        assert!(!t.warnings.is_empty());
    }

    /// A synthetic install whose language archive `langmd.mix` holds `members`.
    fn install(members: &[(&str, Vec<u8>)]) -> Vfs {
        install_archives(&[("langmd.mix", members)])
    }

    /// An archive's members: a name and its bytes each.
    type Members<'a> = &'a [(&'a str, Vec<u8>)];

    /// A synthetic install of the loose top-level archives `archives`, each
    /// holding its members (and a filler, so that none is empty).
    fn install_archives(archives: &[(&str, Members<'_>)]) -> Vfs {
        use glasnost_fmt::mix::{MixWriter, WriteLayout, id_hash};
        use glasnost_vfs::{GameOptions, MemSource, PickedFile};
        let picked = archives
            .iter()
            .map(|(name, members)| {
                let mut files: Vec<_> = members
                    .iter()
                    .map(|(n, b)| (id_hash(n), b.clone()))
                    .collect();
                files.push((id_hash("filler.ini"), b"[Filler]\n".to_vec()));
                let bytes = MixWriter {
                    layout: WriteLayout::Plain,
                    files,
                }
                .write();
                PickedFile {
                    path: (*name).into(),
                    source: std::rc::Rc::new(MemSource(bytes)),
                }
            })
            .collect();
        let mut vfs = Vfs::default();
        pollster::block_on(vfs.mount_install(picked));
        pollster::block_on(vfs.mount_startup(GameOptions::default()));
        vfs
    }

    /// spec: S-0015 claim 1 (`ra2md.csf` is resolved as S-0005 claim 9 gives while only the two
    /// language archives are mounted: a copy in the base language archive is read, and a copy
    /// that only a later archive of the search order holds is not, so the table cannot be
    /// resolved and the program refuses to start, S-0005 claim 16) (seam sweep 6: intake 109's
    /// row)
    #[test]
    fn seams6_the_table_is_resolved_among_the_language_archives_only() {
        let good = Csf {
            version: 3,
            language: 0,
            unused: 0,
            labels: vec![CsfLabel {
                name: b"Probe".to_vec(),
                strings: vec![CsfString {
                    units: u("shown"),
                    extra: None,
                }],
            }],
        }
        .write();
        let base = install_archives(&[
            ("langmd.mix", &[]),
            ("language.mix", &[("ra2md.csf", good.clone())]),
        ]);
        let t = pollster::block_on(read(&base)).expect("the base language archive's copy");
        assert_eq!(t.find(b"probe"), Found::Text(u("shown")));
        let later = install_archives(&[
            ("langmd.mix", &[]),
            ("language.mix", &[]),
            ("ra2md.mix", &[("ra2md.csf", good)]),
        ]);
        assert!(
            later.resolve(FILE).is_some(),
            "set-up: the later archive is in the search order"
        );
        assert!(
            pollster::block_on(read(&later)).is_err(),
            "a copy only a later archive holds is not read"
        );
    }

    /// spec: S-0015 claims 1 and 2 (the program reads `ra2md.csf`, a member of the language
    /// archive, and never `ra2.csf`; a missing file or a header that fails the checks is a table
    /// that cannot be resolved)
    #[test]
    fn s0015_claims_1_and_2_the_file() {
        let good = Csf {
            version: 3,
            language: 0,
            unused: 0,
            labels: vec![CsfLabel {
                name: b"Probe".to_vec(),
                strings: vec![CsfString {
                    units: u("shown"),
                    extra: None,
                }],
            }],
        }
        .write();
        let t = pollster::block_on(read(&install(&[("ra2md.csf", good.clone())]))).unwrap();
        assert_eq!(t.find(b"probe"), Found::Text(u("shown")));
        let mut bad = good.clone();
        bad[0] = b'X';
        assert!(pollster::block_on(read(&install(&[("ra2md.csf", bad)]))).is_err());
        assert!(pollster::block_on(read(&install(&[]))).is_err(), "no file");
        assert!(
            pollster::block_on(read(&install(&[("ra2.csf", good)]))).is_err(),
            "ra2.csf alone is never read"
        );
    }

    /// spec: S-0004 claim 17 (Reading the label: a 31-byte text value; no label gives empty text,
    /// never the type name; Resolving it) and S-0015 claim 8 (the placeholder for a missing entry;
    /// our stand-in only without a table)
    #[test]
    fn claim_17_labels_and_resolving() {
        assert_eq!(label(None), None);
        let long = b"0123456789012345678901234567890123";
        assert_eq!(label(Some(long)), Some(&long[..31]));
        assert_eq!(label(Some(b"Name:X")), Some(&b"Name:X"[..]));
        let t = table(&[("Name:X", &["Shown"]), ("Empty", &[])]);
        assert_eq!(resolve(Some(&t), None, "TYPE"), u(""));
        assert_eq!(resolve(Some(&t), Some(b"name:x"), "TYPE"), u("Shown"));
        assert_eq!(resolve(Some(&t), Some(b"Empty"), "TYPE"), u(""));
        assert_eq!(
            resolve(Some(&t), Some(b"Other"), "TYPE"),
            u("MISSING:'Other'")
        );
        assert_eq!(resolve(None, Some(b"Name:X"), "TYPE"), u("TYPE"));
        assert_eq!(resolve(None, None, "TYPE"), u(""));
    }

    #[test]
    fn mod_strings_parse_validation_and_overrides() {
        let json = br#"{
            "schema": 1,
            "labels": {
                "NAME:E1": "Rifle Trooper",
                "TXT_SHADOW": "Uncharted",
                "LONG_CUSTOM_LABEL_THAT_EXCEEDS_THIRTY_ONE_BYTES": "Long Value"
            },
            "units": {
                "LANTERN": "Relay Rover",
                "vehicle:DUAL": "Dual Tank",
                "building:DUAL": "Dual Depot",
                "SUPERWEAPON:NUKE": "Star Strike"
            },
            "countries": {
                "Frost": "Northern Frost"
            }
        }"#;
        let parsed = ModStrings::parse(json).unwrap();
        assert_eq!(parsed.len(), 8);
        assert_eq!(parsed.find_country("frost"), Some("Northern Frost"));
        assert_eq!(parsed.find_country("UNKNOWN"), None);

        let base = table(&[("NAME:E1", &["Old E1"]), ("KEEP", &["Base Kept"])]);
        let layered = base.with_overrides(&parsed);
        // Base table must remain untouched.
        assert_eq!(base.find(b"NAME:E1"), Found::Text(u("Old E1")));
        assert_eq!(base.find_unit(Kind::Vehicles, "LANTERN"), None);
        assert_eq!(base.find_country("Frost"), None);
        // Layered table resolves overrides first, including labels > 31 bytes.
        assert_eq!(layered.find(b"name:e1"), Found::Text(u("Rifle Trooper")));
        assert_eq!(layered.find(b"TXT_SHADOW"), Found::Text(u("Uncharted")));
        assert_eq!(
            layered.find(b"long_custom_label_that_exceeds_thirty_one_bytes"),
            Found::Text(u("Long Value"))
        );
        assert_eq!(layered.find(b"KEEP"), Found::Text(u("Base Kept")));
        assert_eq!(
            layered.find_unit(Kind::Vehicles, "lantern"),
            Some(u("Relay Rover").as_slice())
        );
        assert_eq!(
            layered.find_unit(Kind::Vehicles, "DUAL"),
            Some(u("Dual Tank").as_slice())
        );
        assert_eq!(
            layered.find_unit(Kind::Buildings, "dual"),
            Some(u("Dual Depot").as_slice())
        );
        assert_eq!(
            layered.find_unit(Kind::Infantry, "DUAL"),
            None,
            "kind-qualified entries do not match other kinds"
        );
        assert_eq!(
            layered.find_unit(Kind::Superweapons, "nuke"),
            Some(u("Star Strike").as_slice())
        );

        let only_ov = StringTable::from_overrides(&parsed);
        assert!(!only_ov.has_base());
        assert!(base.has_base());
        assert!(layered.has_base());
        assert_eq!(only_ov.find(b"NAME:E1"), Found::Text(u("Rifle Trooper")));
        assert_eq!(only_ov.find(b"KEEP"), Found::Missing);
        assert_eq!(
            resolve(Some(&only_ov), Some(b"NAME:E1"), "FALLBACK"),
            u("Rifle Trooper")
        );
        assert_eq!(
            resolve(Some(&only_ov), Some(b"KEEP"), "FALLBACK"),
            u("FALLBACK"),
            "override-only table must fall back to stand_in, not MISSING placeholder"
        );
        assert_eq!(
            resolve(Some(&layered), Some(b"UNMAPPED"), "FALLBACK"),
            u("MISSING:'UNMAPPED'"),
            "base-backed layered table still shows MISSING placeholder"
        );

        // Separate maps prevent bare raw IDs from colliding with kind-qualified keys,
        // and allow ':' inside the id portion of a known kind-qualified key.
        let colon_ov = ModStrings::parse(
            serde_json::json!({
                "schema": 1,
                "units": {
                    "building:FOO": "Building Foo",
                    "vehicle:mod:tank": "Mod Tank"
                }
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let mut with_bare_colon = colon_ov.clone();
        with_bare_colon
            .units
            .insert(b"building:foo".to_vec(), u("Literal Raw"));
        let colon_table = StringTable::from_overrides(&colon_ov);
        assert_eq!(
            colon_table.find_unit(Kind::Buildings, "FOO"),
            Some(u("Building Foo").as_slice())
        );
        assert_eq!(
            colon_table.find_unit(Kind::Vehicles, "building:FOO"),
            None,
            "raw ID 'building:FOO' must never match qualified ('building', 'foo')"
        );
        assert_eq!(
            colon_table.find_unit(Kind::Vehicles, "mod:tank"),
            Some(u("Mod Tank").as_slice())
        );
        assert_eq!(colon_table.find_unit(Kind::Buildings, "mod:tank"), None);
        let manual_table = StringTable::from_overrides(&with_bare_colon);
        assert_eq!(
            manual_table.find_unit(Kind::Vehicles, "building:FOO"),
            Some(u("Literal Raw").as_slice())
        );
        assert_eq!(
            manual_table.find_unit(Kind::Buildings, "FOO"),
            Some(u("Building Foo").as_slice())
        );

        // Multi-line labels and CSF space normalisation on label overrides.
        let multiline = ModStrings::parse(
            serde_json::json!({
                "schema": 1,
                "labels": {
                    "TXT_PRICE": "%s\n$%d",
                    "TXT_NORM": "  two  words \n  next  "
                }
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let multi_table = StringTable::from_overrides(&multiline);
        assert_eq!(multi_table.find(b"TXT_PRICE"), Found::Text(u("%s\n$%d")));
        assert_eq!(
            multi_table.find(b"TXT_NORM"),
            Found::Text(u("two words\nnext"))
        );

        // apply_country_names maps known IDs, falls back for unmapped IDs, and clears when None.
        let mut setup = SetupRules {
            money: 1000,
            money_range: (0, 2000, 100),
            units: 1,
            units_range: (0, 5),
            bases: true,
            flags: [false; 5],
            game_speed: 3,
            countries: vec!["Frost".into(), "Ember".into()],
            country_names: Vec::new(),
            mod_ais: Vec::new(),
            colours: Vec::new(),
        };
        apply_country_names(&mut setup, Some(&parsed));
        assert_eq!(setup.country_names, vec!["Northern Frost", "Ember"]);
        apply_country_names(&mut setup, None);
        assert!(setup.country_names.is_empty());

        // Unicode single-line values are permitted.
        let uni = serde_json::json!({"schema": 1, "labels": {"UI:TITLE": "Glåsnost — 北"}});
        let uni = ModStrings::parse(uni.to_string().as_bytes()).unwrap();
        assert_eq!(
            StringTable::from_overrides(&uni).find(b"ui:title"),
            Found::Text(u("Glåsnost — 北"))
        );

        // Reject invalid inputs.
        for bad in [
            r#"[]"#,
            r#"{"schema":2,"labels":{"A":"b"}}"#,
            r#"{"schema":1}"#,
            r#"{"schema":1,"labels":{},"units":{},"countries":{}}"#,
            r#"{"schema":1,"labels":null}"#,
            r#"{"schema":1,"extra":{"A":"b"}}"#,
            r#"{"schema":1,"labels":{"A":"1"},"labels":{"B":"2"}}"#,
            r#"{"schema":1,"labels":{"A":"1","A":"2"}}"#,
            r#"{"schema":1,"labels":{"Name:A":"1","name:a":"2"}}"#,
            r#"{"schema":1,"labels":{" BAD":"1"}}"#,
            r#"{"schema":1,"labels":{"A":"line1\r\nline2"}}"#,
            r#"{"schema":1,"labels":{"A":"line1\tline2"}}"#,
            r#"{"schema":1,"labels":{"A":"bad\u0000nul"}}"#,
            r#"{"schema":1,"labels":{"A":"bad\u0085c1"}}"#,
            r#"{"schema":1,"labels":{"A":""}}"#,
            r#"{"schema":1,"labels":{"A":"   "}}"#,
            r#"{"schema":1,"labels":{"A":"\n\n"}}"#,
            r#"{"schema":1,"units":{"A":"line1\nline2"}}"#,
            r#"{"schema":1,"units":{"A":"   "}}"#,
            r#"{"schema":1,"countries":{"A":"line1\nline2"}}"#,
            r#"{"schema":1,"countries":{"A":"   "}}"#,
            r#"{"schema":1,"units":{"bogus:E1":"Bad"}}"#,
            r#"{"schema":1,"units":{"vehicle:":"Bad"}}"#,
            r#"{"schema":1,"units":{"vehicle: E1":"Bad"}}"#,
            r#"{"schema":1,"units":{":E1":"Bad"}}"#,
        ] {
            assert!(
                ModStrings::parse(bad.as_bytes()).is_err(),
                "expected rejection for {bad}"
            );
        }
        // Parse errors must not echo untrusted JSON keys or prefixes.
        let secret_field_err =
            ModStrings::parse(br#"{"schema":1,"secret_key_xyz":{"A":"b"}}"#).unwrap_err();
        assert!(
            !secret_field_err.contains("secret_key_xyz"),
            "error echoed untrusted field: {secret_field_err}"
        );
        let secret_prefix_err =
            ModStrings::parse(br#"{"schema":1,"units":{"secret_pref:E1":"b"}}"#).unwrap_err();
        assert!(
            !secret_prefix_err.contains("secret_pref"),
            "error echoed untrusted prefix: {secret_prefix_err}"
        );
        // Eager MAX_ENTRIES enforcement spans all three sections.
        let mut labels = serde_json::Map::new();
        for i in 0..1000 {
            labels.insert(format!("L{i}"), serde_json::json!("v"));
        }
        let mut units = serde_json::Map::new();
        for i in 0..1000 {
            units.insert(format!("U{i}"), serde_json::json!("v"));
        }
        let mut countries = serde_json::Map::new();
        for i in 0..49 {
            countries.insert(format!("C{i}"), serde_json::json!("v"));
        }
        assert!(
            ModStrings::parse(
                serde_json::json!({
                    "schema": 1,
                    "labels": labels,
                    "units": units,
                    "countries": countries
                })
                .to_string()
                .as_bytes()
            )
            .is_err()
        );
        let long_key = "K".repeat(MAX_KEY_BYTES + 1);
        assert!(
            ModStrings::parse(
                serde_json::json!({"schema": 1, "labels": {long_key: "v"}})
                    .to_string()
                    .as_bytes()
            )
            .is_err()
        );
        let long_val = "V".repeat(MAX_VALUE_BYTES + 1);
        assert!(
            ModStrings::parse(
                serde_json::json!({"schema": 1, "labels": {"K": long_val}})
                    .to_string()
                    .as_bytes()
            )
            .is_err()
        );
        let mut big = serde_json::Map::new();
        for i in 0..=MAX_ENTRIES {
            big.insert(format!("K{i}"), serde_json::json!("v"));
        }
        assert!(
            ModStrings::parse(
                serde_json::json!({"schema": 1, "labels": big})
                    .to_string()
                    .as_bytes()
            )
            .is_err()
        );
        let oversized = vec![b' '; MAX_BYTES + 1];
        assert!(ModStrings::parse(&oversized).is_err());
    }
}
