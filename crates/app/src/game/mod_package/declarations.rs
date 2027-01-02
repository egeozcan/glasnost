//! Schema 1 library declarations (Glasnost design, #636). Check everything
//! local to a manifest here. Only the selected packages can resolve imports.

use std::collections::BTreeSet;

use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::value::RawValue;

use super::{EffectTrigger, MAX_RELATIONS, Manifest, object, present};
use crate::art::EffectGrid;
use crate::game::mod_store::valid_sha256;

// Each kind has its own declaration limit, independent of the number of
// reachable modules or applied rules and effects in a composed selection.
const MAX_ITEMS: usize = 32;

/// A direct library dependency. All declared constraints must match.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Dependency {
    /// Explicit manifest ID of the provider.
    pub id: String,
    /// Exact provider manifest version, when pinned.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub version: Option<String>,
    /// Lowercase hex SHA-256 of the entire provider ZIP, when pinned.
    #[serde(
        default,
        deserialize_with = "present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModuleFile {
    pub(super) name: String,
    pub(super) file: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct ModuleImport {
    pub(super) from: String,
    pub(super) name: String,
    #[serde(rename = "as")]
    pub(super) alias: String,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct RuleImport {
    pub(super) from: String,
    pub(super) name: String,
}

#[derive(Default)]
pub(super) struct Declarations {
    pub(super) modules: Vec<ModuleFile>,
    pub(super) dependencies: Vec<Dependency>,
    pub(super) export_modules: Vec<String>,
    pub(super) export_rules: Vec<ModuleFile>,
    pub(super) export_assets: Vec<(String, EffectGrid)>,
    pub(super) import_modules: Vec<ModuleImport>,
    pub(super) import_rules: Vec<RuleImport>,
    pub(super) import_assets: Vec<(RuleImport, EffectTrigger)>,
}

// Exported modules are names. Every other list item must pass through
// object() to reject positional arrays and detect duplicate fields.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Group<T> {
    #[serde(default = "Vec::new")]
    modules: Vec<T>,
    #[serde(default)]
    rules: Vec<Box<RawValue>>,
    #[serde(default)]
    assets: Vec<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetExport {
    name: String,
    file: String,
    columns: u32,
    rows: u32,
    #[serde(default)]
    offset: [i32; 2],
    #[serde(default, deserialize_with = "present")]
    scale: Option<u8>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AssetImport {
    from: String,
    name: String,
    on: String,
    #[serde(default, deserialize_with = "present")]
    target: Option<String>,
}

fn entries<T: DeserializeOwned>(
    raw: &[Box<RawValue>],
    field: &str,
    limit: usize,
) -> Result<Vec<T>, String> {
    if raw.len() > limit {
        return Err(format!("mod.json {field}: use at most {limit} entries"));
    }
    raw.iter()
        .enumerate()
        .map(|(i, value)| {
            object(value.get().as_bytes())
                .map_err(|why| format!("mod.json {field} {}: {why}", i + 1))
        })
        .collect()
}

fn check_name(field: &str, name: &str) -> Result<(), String> {
    if !glasnost_lua::valid_module_name(name) {
        return Err(format!("mod.json {field}: invalid logical name"));
    }
    Ok(())
}

fn unique_name(names: &mut BTreeSet<String>, field: &str, name: &str) -> Result<(), String> {
    check_name(field, name)?;
    if !names.insert(name.to_owned()) {
        return Err(format!("mod.json {field}: duplicate name '{name}'"));
    }
    Ok(())
}

impl Declarations {
    pub(super) fn parse(m: &Manifest) -> Result<Self, String> {
        let mut result = Self {
            modules: entries(&m.modules, "modules", MAX_ITEMS)?,
            dependencies: entries(&m.dependencies, "dependencies", MAX_RELATIONS)?,
            ..Self::default()
        };
        let mut names = BTreeSet::new();
        for module in &result.modules {
            unique_name(&mut names, "modules", &module.name)?;
        }
        if !result.dependencies.is_empty() {
            result.check_dependencies(m)?;
        }
        // Check the public subset before aliases enter the local namespace.
        if let Some(raw) = &m.exports {
            if m.id.is_none() {
                return Err("mod.json exports: declare an explicit mod id".into());
            }
            result.parse_exports(raw, &names)?;
        }
        if let Some(raw) = &m.imports {
            result.parse_imports(raw, &mut names)?;
        }
        Ok(result)
    }

    fn check_dependencies(&self, m: &Manifest) -> Result<(), String> {
        let fallback = super::fallback_id(&m.name);
        let ids: Vec<_> = self.dependencies.iter().map(|d| d.id.clone()).collect();
        super::validate_relations("dependencies", &ids, m.id.as_deref().unwrap_or(&fallback))?;
        for dep in &self.dependencies {
            let id = &dep.id;
            if m.requires.contains(id) || m.conflicts.contains(id) {
                return Err(format!(
                    "mod.json dependencies: '{id}' cannot also be in requires or conflicts"
                ));
            }
            if dep.version.is_none() && dep.sha256.is_none() {
                return Err(format!(
                    "mod.json dependencies: pin '{id}' by version or sha256"
                ));
            }
            if dep
                .version
                .as_deref()
                .is_some_and(|s| !super::valid_version(s))
            {
                return Err(format!("mod.json dependencies: invalid version for '{id}'"));
            }
            if dep.sha256.as_deref().is_some_and(|s| !valid_sha256(s)) {
                return Err(format!("mod.json dependencies: invalid sha256 for '{id}'"));
            }
        }
        Ok(())
    }

    fn parse_exports(&mut self, raw: &RawValue, locals: &BTreeSet<String>) -> Result<(), String> {
        let group: Group<String> =
            object(raw.get().as_bytes()).map_err(|why| format!("mod.json exports: {why}"))?;
        if group.modules.is_empty() && group.rules.is_empty() && group.assets.is_empty() {
            return Err("mod.json exports: declare at least one module, rule or asset".into());
        }
        if group.modules.len() > MAX_ITEMS {
            return Err(format!(
                "mod.json exports.modules: use at most {MAX_ITEMS} entries"
            ));
        }
        let mut names = BTreeSet::new();
        for name in &group.modules {
            unique_name(&mut names, "exports.modules", name)?;
            if !locals.contains(name) {
                return Err(format!(
                    "mod.json exports.modules: '{name}' is not a local module"
                ));
            }
        }
        self.export_modules = group.modules;
        self.export_rules = entries(&group.rules, "exports.rules", MAX_ITEMS)?;
        names.clear();
        for rule in &self.export_rules {
            unique_name(&mut names, "exports.rules", &rule.name)?;
        }
        names.clear();
        for asset in entries::<AssetExport>(&group.assets, "exports.assets", MAX_ITEMS)? {
            unique_name(&mut names, "exports.assets", &asset.name)?;
            // Match EffectGrid's metadata checks before reading any image.
            let frames = u64::from(asset.columns) * u64::from(asset.rows);
            if !(1..=64).contains(&frames) || asset.offset.iter().any(|v| v.unsigned_abs() > 512) {
                return Err(
                    "mod.json exports.assets: use 1-64 effect frames and offsets within 512 pixels"
                        .into(),
                );
            }
            let grid = EffectGrid::new(
                asset.file,
                asset.columns,
                asset.rows,
                asset.offset,
                asset.scale.unwrap_or(1),
            );
            grid.max_bytes()
                .map_err(|why| format!("mod.json exports.assets: {why}"))?;
            self.export_assets.push((asset.name, grid));
        }
        Ok(())
    }

    fn check_import(&self, field: &str, from: &str, name: &str) -> Result<(), String> {
        check_name(field, name)?;
        if !super::valid_slug(from) {
            return Err(format!("mod.json {field}: invalid provider id"));
        }
        if !self.dependencies.iter().any(|dep| dep.id == from) {
            return Err(format!(
                "mod.json {field}: declare '{from}' in dependencies"
            ));
        }
        Ok(())
    }

    fn parse_imports(
        &mut self,
        raw: &RawValue,
        names: &mut BTreeSet<String>,
    ) -> Result<(), String> {
        let group: Group<Box<RawValue>> =
            object(raw.get().as_bytes()).map_err(|why| format!("mod.json imports: {why}"))?;
        self.import_modules = entries(&group.modules, "imports.modules", MAX_ITEMS)?;
        for module in &self.import_modules {
            self.check_import("imports.modules", &module.from, &module.name)?;
            unique_name(names, "imports.modules alias", &module.alias)?;
        }
        self.import_rules = entries(&group.rules, "imports.rules", MAX_ITEMS)?;
        let mut rules = BTreeSet::new();
        for rule in &self.import_rules {
            self.check_import("imports.rules", &rule.from, &rule.name)?;
            if !rules.insert((&rule.from, &rule.name)) {
                return Err(format!(
                    "mod.json imports.rules: duplicate rule '{}:{}'",
                    rule.from, rule.name
                ));
            }
        }
        let mut triggers = BTreeSet::new();
        for asset in entries::<AssetImport>(&group.assets, "imports.assets", MAX_ITEMS)? {
            self.check_import("imports.assets", &asset.from, &asset.name)?;
            let trigger = asset.trigger()?;
            if !triggers.insert(trigger.clone()) {
                return Err("mod.json imports.assets: duplicate effect trigger".into());
            }
            self.import_assets.push((
                RuleImport {
                    from: asset.from,
                    name: asset.name,
                },
                trigger,
            ));
        }
        Ok(())
    }
}

impl AssetImport {
    fn trigger(&self) -> Result<EffectTrigger, String> {
        if self
            .target
            .as_deref()
            .is_some_and(|s| !super::valid_effect_target(s))
        {
            return Err("mod.json imports.assets: invalid effect target".into());
        }
        match (self.on.as_str(), &self.target) {
            ("destroyed", None) => Ok(EffectTrigger::VehicleDestroyed),
            ("destroyed", Some(id)) => Ok(EffectTrigger::UnitDestroyed(id.to_ascii_uppercase())),
            ("anim", Some(id)) => Ok(EffectTrigger::Anim(id.to_ascii_uppercase())),
            ("anim", None) => {
                Err("mod.json imports.assets: 'anim' effect requires a target".into())
            }
            _ => Err("mod.json imports.assets: 'on' must be 'destroyed' or 'anim'".into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::{Value, json};

    use super::*;

    fn parse(mut fields: Value) -> Result<Declarations, String> {
        fields["schema"] = json!(1);
        fields["name"] = json!("Blue Gate");
        Manifest::parse(&serde_json::to_vec(&fields).unwrap(), None).map(|(_, decl)| decl)
    }

    #[test]
    fn library_objects_reject_arrays_duplicates_unknown_fields_and_nulls() {
        for fields in [
            r#""modules":null"#,
            r#""modules":[["a","a.lua"]]"#,
            r#""modules":[{"name":"a","name":"b","file":"a.lua"}]"#,
            r#""dependencies":[["base","1"]]"#,
            r#""dependencies":[{"id":"base","version":"1","version":"2"}]"#,
            r#""dependencies":[{"id":"base","version":"1","sha256":null}]"#,
            r#""dependencies":[{"id":"base","version":"1","optional":true}]"#,
            r#""exports":null"#,
            r#""exports":[[],[],[]]"#,
            r#""exports":{"rules":[["a","a.jsonc"]]}"#,
            r#""exports":{"rules":[{"name":"a","file":"a.jsonc","on":"anim"}]}"#,
            r#""exports":{"assets":[{"name":"a","file":"a.png","columns":1,"rows":1,"scale":null}]}"#,
            r#""imports":null"#,
            r#""imports":{"rules":null}"#,
            r#""imports":{"modules":[],"modules":[]}"#,
            r#""imports":{"files":[]}"#,
            r#""imports":[[],[],[]]"#,
            r#""dependencies":[{"id":"base","version":"1"}],"imports":{"modules":[["base","a","b"]]}"#,
            r#""dependencies":[{"id":"base","version":"1"}],"imports":{"rules":[{"from":"base","name":"a","file":"a.jsonc"}]}"#,
            r#""dependencies":[{"id":"base","version":"1"}],"imports":{"assets":[{"from":"base","name":"a","on":"destroyed","target":null}]}"#,
        ] {
            let text =
                format!(r#"{{"schema":1,"name":"Gate","id":"gate","ai":"bot.lua",{fields}}}"#);
            assert!(Manifest::parse(text.as_bytes(), None).is_err(), "{fields}");
        }
    }

    #[test]
    fn pins_require_valid_distinct_providers_and_preserve_both_constraints() {
        let pins = json!([
            {"id":"base","version":"v1.0+build-2","sha256":"af".repeat(32)},
            {"id":"extra","sha256":"0".repeat(64)},
            {"id":"third","version":"2"}
        ]);
        let parsed =
            parse(json!({"ai":"main.lua","dependencies":pins,"load_after":["base"]})).unwrap();
        assert_eq!(serde_json::to_value(parsed.dependencies).unwrap(), pins);
        for bad in [
            json!({"id":"base"}),
            json!({"id":"Base","version":"1"}),
            json!({"id":"blue-gate","version":"1"}),
            json!({"id":"base","version":"*"}),
            json!({"id":"base","version":"1","sha256":"a".repeat(63)}),
            json!({"id":"base","sha256":"A".repeat(64)}),
            json!({"id":"base","version":"1","sha256":"g".repeat(64)}),
        ] {
            assert!(
                parse(json!({"ai":"a.lua","dependencies":[bad]})).is_err(),
                "{bad}"
            );
        }
        for mut fields in [
            json!({"id":"base"}),
            json!({"requires":["base"]}),
            json!({"conflicts":["extra"]}),
        ] {
            fields["ai"] = json!("a.lua");
            fields["dependencies"] = pins.clone();
            assert!(parse(fields).is_err());
        }
        let duplicate = json!([{"id":"base","version":"1"},{"id":"base","version":"2"}]);
        assert!(parse(json!({"ai":"a.lua","dependencies":duplicate})).is_err());
    }

    #[test]
    fn exports_require_an_id_valid_grids_and_unique_names_within_each_kind() {
        let mut fields = json!({
            "modules":[{"name":"shared","file":"a.lua"}],
            "exports":{
                "modules":["shared"],
                "rules":[{"name":"shared","file":"a.jsonc"}],
                "assets":[{"name":"shared","file":"a.png","columns":8,"rows":8,"offset":[512,-512],"scale":4}]
            }
        });
        assert!(parse(fields.clone()).is_err());
        fields["id"] = json!("base");
        assert!(parse(fields.clone()).is_ok());
        for (pointer, replacement) in [
            ("/exports/assets/0/columns", json!(9)),
            ("/exports/assets/0/rows", json!(0)),
            ("/exports/assets/0/scale", json!(5)),
            ("/exports/assets/0/offset", json!([0, -513])),
            ("/exports/assets/0/name", json!("bad.lua")),
        ] {
            let mut bad = fields.clone();
            *bad.pointer_mut(pointer).unwrap() = replacement;
            assert!(parse(bad).is_err(), "{pointer}");
        }
        for pointer in ["/modules", "/exports/rules", "/exports/assets"] {
            let mut bad = fields.clone();
            let list = bad.pointer_mut(pointer).unwrap().as_array_mut().unwrap();
            let mut other = list[0].clone();
            other["file"] = json!(format!("another-{}", other["file"].as_str().unwrap()));
            list.push(other);
            assert!(parse(bad).is_err(), "{pointer}");
        }
    }

    #[test]
    fn imports_require_direct_dependencies_and_disjoint_local_names() {
        let valid = json!({
            "id":"child",
            "dependencies":[{"id":"base","version":"1"}],
            "modules":[{"name":"local.one","file":"src/one.lua"}],
            "exports":{"modules":["local.one"]},
            "imports":{
                "modules":[{"from":"base","name":"a","as":"first"},{"from":"base","name":"a","as":"other"}],
                "rules":[{"from":"base","name":"setup"}],
                "assets":[
                    {"from":"base","name":"fx.flash","on":"destroyed","target":"widget"},
                    {"from":"base","name":"fx.flash","on":"anim","target":"widget"},
                    {"from":"base","name":"fx.flash","on":"destroyed"}
                ]
            }
        });
        let parsed = parse(valid.clone()).unwrap();
        assert_eq!(parsed.import_modules[1].alias, "other");
        assert_eq!(
            parsed.import_assets[0].1,
            EffectTrigger::UnitDestroyed("WIDGET".into())
        );
        assert_eq!(
            parsed.import_assets[1].1,
            EffectTrigger::Anim("WIDGET".into())
        );
        assert_eq!(parsed.import_assets[2].1, EffectTrigger::VehicleDestroyed);
        for (pointer, replacement) in [
            ("/exports", json!({})),
            ("/exports/modules", json!(["first"])),
            ("/exports/modules", json!(["local.one", "local.one"])),
            ("/modules/0/name", json!("bad.lua")),
            ("/imports/modules/0/as", json!("local.one")),
            ("/imports/modules/0/as", json!("other")),
            ("/imports/modules/0/as", json!("Upper")),
            ("/imports/modules/0/name", json!("../bad")),
            ("/imports/modules/0/from", json!("unknown")),
            ("/imports/rules/0/from", json!("unknown")),
            ("/imports/rules/0/name", json!("a..b")),
            (
                "/imports/rules",
                json!([valid["imports"]["rules"][0], valid["imports"]["rules"][0]]),
            ),
            ("/imports/assets/0/from", json!("unknown")),
            ("/imports/assets/0/name", json!("x".repeat(65))),
            ("/imports/assets/0/target", json!(" widget")),
            (
                "/imports/assets/1",
                json!({"from":"base","name":"a","on":"destroyed","target":"WIDGET"}),
            ),
            ("/imports/assets/2/on", json!("anim")),
            ("/imports/assets/2/on", json!("unknown")),
        ] {
            let mut fields = valid.clone();
            *fields.pointer_mut(pointer).unwrap() = replacement;
            assert!(parse(fields).is_err(), "{pointer}");
        }
        for legacy in ["requires", "load_after"] {
            let mut fields = valid.clone();
            fields.as_object_mut().unwrap().remove("dependencies");
            fields[legacy] = json!(["base"]);
            assert!(parse(fields).is_err());
        }
    }

    #[test]
    fn declaration_limits_apply_per_kind_and_only_real_content_counts() {
        let mut deps: Vec<_> = (0..8)
            .map(|i| json!({"id":format!("dep{i}"),"version":"1"}))
            .collect();
        let mut modules: Vec<_> = (0..32)
            .map(|i| json!({"name":format!("m{i}"),"file":format!("m{i}.lua")}))
            .collect();
        let mut imports: Vec<_> = (0..32)
            .map(|i| json!({"from":"dep0","name":"a","as":format!("alias{i}")}))
            .collect();
        let mut fields =
            json!({"dependencies":deps,"modules":modules,"imports":{"modules":imports}});
        assert!(parse(fields.clone()).is_err());
        fields["imports"]["rules"] = json!([{"from":"dep0","name":"setup"}]);
        assert!(parse(fields.clone()).is_ok());
        deps.push(json!({"id":"dep8","version":"1"}));
        modules.push(json!({"name":"extra","file":"extra.lua"}));
        imports.push(json!({"from":"dep0","name":"a","as":"extra"}));
        for (pointer, items) in [
            ("/dependencies", deps),
            ("/modules", modules),
            ("/imports/modules", imports),
        ] {
            let mut over = fields.clone();
            *over.pointer_mut(pointer).unwrap() = Value::Array(items);
            assert!(parse(over).is_err(), "{pointer}");
        }
    }
}
