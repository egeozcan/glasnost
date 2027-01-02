//! Two-source authoring helper (`mod_tool pack --split-cosmetics <dir> <base.zip>`).
//!
//! Packs `<dir>/mod.json` verbatim into an immutable shared `<base.zip>` while
//! reserving case-folded `visuals/` at the base `Source::read` boundary, and
//! optionally synthesizes a client-only cosmetic sidecar `<base>-visuals.zip`
//! from `<dir>/visuals/`.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use serde_json::value::RawValue;
use serde_json::{Map, Value, json};

use super::library::MAX_EFFECT_PIXELS;
use super::pack::{
    pack_bytes_with_manifest, pack_bytes_with_reserved, publish_new, source::Source,
};
use super::{
    MAX_EFFECTS, ModPackage, TargetGame, archive, campaign, mod_audio, mod_tileset, mod_vfx,
    object, present, strings, valid_slug,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct VisualsManifest {
    #[serde(default, deserialize_with = "present")]
    vfx: Option<String>,
    #[serde(default, deserialize_with = "present")]
    tilesets: Option<String>,
    #[serde(default, deserialize_with = "present")]
    art: Option<String>,
    #[serde(default, deserialize_with = "present")]
    strings: Option<String>,
    #[serde(default, deserialize_with = "present")]
    audio: Option<String>,
    #[serde(default, deserialize_with = "present")]
    vehicle_destroyed: Option<Box<RawValue>>,
    #[serde(default)]
    effects: Vec<Box<RawValue>>,
}

impl VisualsManifest {
    fn is_empty(&self) -> bool {
        self.vfx.is_none()
            && self.tilesets.is_none()
            && self.art.is_none()
            && self.strings.is_none()
            && self.audio.is_none()
            && self.vehicle_destroyed.is_none()
            && self.effects.is_empty()
    }
}

/// Derive a guaranteed valid, bounded (`<= 32` chars), case-insensitively
/// distinct display name for the `-visuals` sidecar package.
pub(super) fn derive_visuals_name(base_name: &str) -> String {
    let prefix = |max_len: usize| -> String {
        let slice = if base_name.len() > max_len {
            &base_name[..max_len]
        } else {
            base_name
        };
        let trimmed = slice.trim_end();
        if trimmed.is_empty() {
            "Mod".to_owned()
        } else {
            trimmed.to_owned()
        }
    };
    let primary = format!("{} (Visuals)", prefix(22));
    if !primary.eq_ignore_ascii_case(base_name)
        && glasnost_net::lobby::content::valid_label(&primary, 32)
    {
        return primary;
    }
    let fallback = format!("{} (Vis Pack)", prefix(20));
    if !fallback.eq_ignore_ascii_case(base_name)
        && glasnost_net::lobby::content::valid_label(&fallback, 32)
    {
        return fallback;
    }
    "Mod (Vis Pack)".to_owned()
}

fn truncate_slug_stem(stem: &str, max_len: usize) -> &str {
    if stem.len() <= max_len {
        stem
    } else {
        &stem[..max_len]
    }
}

/// Derive a guaranteed valid, bounded (`<= 48` chars), conflict-free slug ID
/// and optional `load_after` list for the `-visuals` sidecar package.
pub(super) fn derive_visuals_id_and_load_after(
    base_pkg: &ModPackage,
) -> Result<(String, Option<Vec<String>>), String> {
    let base_id = base_pkg.effective_id();
    let mut forbidden: BTreeSet<String> = BTreeSet::new();
    if !base_id.is_empty() {
        forbidden.insert(base_id.to_ascii_lowercase());
    }
    for s in base_pkg
        .conflicts()
        .iter()
        .chain(base_pkg.requires())
        .chain(base_pkg.load_after())
    {
        forbidden.insert(s.to_ascii_lowercase());
    }

    let (stem, load_after) = if base_id.is_empty() || !valid_slug(base_id) {
        ("mod", None)
    } else {
        (base_id, Some(vec![base_id.to_owned()]))
    };

    let first = format!("{}-visuals", truncate_slug_stem(stem, 40));
    if valid_slug(&first) && !forbidden.contains(&first) {
        return Ok((first, load_after));
    }
    for n in 2..=99u32 {
        let suffix = format!("-v{n}");
        let cand = format!("{}{suffix}", truncate_slug_stem(stem, 48 - suffix.len()));
        if valid_slug(&cand) && !forbidden.contains(&cand) {
            return Ok((cand, load_after));
        }
    }
    Err("Cannot derive a conflict-free sidecar mod id".into())
}

/// Derive `<base>-visuals.zip` beside `base_zip_out`.
pub(super) fn sidecar_output_path(base_zip_out: &Path) -> PathBuf {
    let file_name = base_zip_out
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("mod.zip");
    let lower = file_name.to_ascii_lowercase();
    let sidecar_name = if lower.ends_with(".zip") {
        let stem = &file_name[..file_name.len() - 4];
        format!("{stem}-visuals.zip")
    } else {
        format!("{file_name}-visuals.zip")
    };
    base_zip_out.with_file_name(sidecar_name)
}

/// Locate a case-insensitive `visuals` child directory inside `dir` without
/// following symlinks.
fn find_visuals_dir(dir: &Path) -> Result<Option<PathBuf>, String> {
    let entries =
        std::fs::read_dir(dir).map_err(|_| "Choose a readable source directory without links")?;
    let mut found: Option<PathBuf> = None;
    for entry in entries {
        let entry = entry.map_err(|_| "Cannot read source directory")?;
        let name = entry.file_name();
        let Some(text) = name.to_str() else {
            continue;
        };
        if text.eq_ignore_ascii_case("visuals") {
            if found.is_some() {
                return Err("visuals: ambiguous directory names differing only in case".into());
            }
            let path = entry.path();
            let meta =
                std::fs::symlink_metadata(&path).map_err(|_| "Cannot inspect visuals directory")?;
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(
                    "visuals: must be a regular directory without symlinks in --split-cosmetics mode"
                        .into(),
                );
            }
            found = Some(path);
        }
    }
    Ok(found)
}

fn load_visuals_declaration(visuals_dir: &Path) -> Result<Option<VisualsManifest>, String> {
    let src = Source::new(visuals_dir)?;
    if src.exists_regular("manifest.json")? {
        let (_, bytes) = src.read("manifest.json", archive::MAX_MANIFEST)?;
        let decl: VisualsManifest =
            object(&bytes).map_err(|why| format!("manifest.json: {why}"))?;
        if decl.is_empty() {
            return Ok(None);
        }
        // Check the original objects before sidecar synthesis converts them to
        // Value, which would silently keep only the last copy of each field.
        let has_grid = decl.vehicle_destroyed.is_some();
        if decl.effects.len() + usize::from(has_grid) > MAX_EFFECTS {
            return Err(format!(
                "manifest.json: use at most {MAX_EFFECTS} mod effects"
            ));
        }
        let manifest_error = |why: String| why.replacen("mod.json", "manifest.json", 1);
        if let Some(raw) = &decl.vehicle_destroyed {
            super::effect_grid(raw).map_err(manifest_error)?;
        }
        super::parse_effect_specs(&decl.effects, has_grid).map_err(manifest_error)?;
        return Ok(Some(decl));
    }
    let discover = |name: &str| {
        src.exists_regular(name)
            .map(|exists| exists.then(|| name.to_owned()))
    };
    let decl = VisualsManifest {
        vfx: discover("vfx.json")?,
        tilesets: discover("tilesets.json")?,
        art: discover("glasnost-art/pack.json")?,
        strings: discover("strings.json")?,
        audio: discover("audio.json")?,
        vehicle_destroyed: None,
        effects: Vec::new(),
    };
    if decl.is_empty() {
        Ok(None)
    } else {
        Ok(Some(decl))
    }
}

fn synthesize_sidecar_manifest(
    base_pkg: &ModPackage,
    decl: &VisualsManifest,
) -> Result<(String, String, Vec<u8>), String> {
    let sidecar_name = derive_visuals_name(base_pkg.name());
    let (sidecar_id, load_after) = derive_visuals_id_and_load_after(base_pkg)?;

    // serde_json::Map uses BTreeMap by default -> canonical sorted-key output.
    let mut map = Map::new();
    map.insert("schema".into(), json!(1));
    map.insert("name".into(), json!(sidecar_name));
    map.insert("id".into(), json!(sidecar_id));
    map.insert("client_only".into(), json!(true));
    if let Some(version) = base_pkg.version() {
        map.insert("version".into(), json!(version));
    }
    if let Some(author) = base_pkg.author() {
        map.insert("author".into(), json!(author));
    }
    if let Some(description) = base_pkg.description() {
        map.insert("description".into(), json!(description));
    }
    if base_pkg.target_game() != TargetGame::Any {
        map.insert("target_game".into(), json!(base_pkg.target_game().as_str()));
    }
    if let Some(after) = load_after {
        map.insert("load_after".into(), json!(after));
    }
    if let Some(vfx) = &decl.vfx {
        map.insert("vfx".into(), json!(vfx));
    }
    if let Some(tilesets) = &decl.tilesets {
        map.insert("tilesets".into(), json!(tilesets));
    }
    if let Some(art) = &decl.art {
        map.insert("art".into(), json!(art));
    }
    if let Some(s) = &decl.strings {
        map.insert("strings".into(), json!(s));
    }
    if let Some(a) = &decl.audio {
        map.insert("audio".into(), json!(a));
    }
    if let Some(vd) = &decl.vehicle_destroyed {
        let v: Value = serde_json::from_str(vd.get())
            .map_err(|_| "visuals/manifest.json: invalid vehicle_destroyed")?;
        map.insert("vehicle_destroyed".into(), v);
    }
    if !decl.effects.is_empty() {
        let mut arr = Vec::with_capacity(decl.effects.len());
        for raw in &decl.effects {
            let v: Value = serde_json::from_str(raw.get())
                .map_err(|_| "visuals/manifest.json: invalid effects entry")?;
            arr.push(v);
        }
        map.insert("effects".into(), Value::Array(arr));
    }

    let bytes =
        serde_json::to_vec(&Value::Object(map)).map_err(|_| "Cannot encode sidecar mod.json")?;
    Ok((sidecar_name, sidecar_id, bytes))
}

/// Validate pairwise compatibility between `base_pkg` and `sidecar_pkg` directly
/// WITHOUT requiring external `base.requires` (e.g., `"core"`) to be present at
/// pack time.
fn validate_pairwise_compatibility(
    base_pkg: &ModPackage,
    sidecar_pkg: &ModPackage,
) -> Result<(), String> {
    if base_pkg.name().eq_ignore_ascii_case(sidecar_pkg.name()) {
        return Err("Sidecar display name collides with base mod".into());
    }
    if !base_pkg.effective_id().is_empty()
        && base_pkg
            .effective_id()
            .eq_ignore_ascii_case(sidecar_pkg.effective_id())
    {
        return Err("Sidecar id collides with base mod".into());
    }
    if base_pkg.target_game() != sidecar_pkg.target_game() {
        return Err("Sidecar target_game does not match base mod".into());
    }
    let matches_id = |pkg: &ModPackage, needle: &str| {
        pkg.id().is_some_and(|id| id.eq_ignore_ascii_case(needle))
            || (!pkg.effective_id().is_empty() && pkg.effective_id().eq_ignore_ascii_case(needle))
    };
    for c in base_pkg.conflicts() {
        if matches_id(sidecar_pkg, c) {
            return Err(format!("Base mod conflicts with sidecar id '{c}'"));
        }
    }
    for c in sidecar_pkg.conflicts() {
        if matches_id(base_pkg, c) {
            return Err(format!("Sidecar conflicts with base mod id '{c}'"));
        }
    }
    // Check combined active resource limits across the pair.
    let mut usage = archive::Usage::default();
    usage.add_active(base_pkg.usage)?;
    usage.add_active(sidecar_pkg.usage)?;

    let effect_pixels = base_pkg
        .unique_effect_pixels()
        .checked_add(sidecar_pkg.unique_effect_pixels())
        .ok_or_else(|| {
            "Base and visuals sidecar combined effect sheets overflow pixel budget".to_owned()
        })?;
    if effect_pixels > MAX_EFFECT_PIXELS {
        return Err(
            "Base and visuals sidecar combined effect sheets exceed 16M pixel budget".into(),
        );
    }
    let effect_count = base_pkg.effect_count() + sidecar_pkg.effect_count();
    if effect_count > MAX_EFFECTS {
        return Err(format!(
            "Base and visuals sidecar combined exceed {MAX_EFFECTS} mod effects"
        ));
    }
    let audio_bytes = base_pkg
        .unique_audio_bytes()
        .checked_add(sidecar_pkg.unique_audio_bytes())
        .ok_or_else(|| {
            "Base and visuals sidecar combined audio overflows byte budget".to_owned()
        })?;
    if audio_bytes > mod_audio::MAX_AUDIO_BYTES {
        return Err("Base and visuals sidecar combined audio exceeds 32 MiB budget".into());
    }
    let campaign_art_pixels = base_pkg
        .campaign_art_pixels()
        .checked_add(sidecar_pkg.campaign_art_pixels())
        .ok_or_else(|| {
            "Base and visuals sidecar combined campaign art overflows pixel budget".to_owned()
        })?;
    if campaign_art_pixels > campaign::ACTIVE_CAMPAIGN_ART_PIXELS {
        return Err(
            "Base and visuals sidecar combined campaign art exceeds 4M pixel budget".into(),
        );
    }
    let campaign_text_bytes = base_pkg
        .campaign_text_bytes()
        .checked_add(sidecar_pkg.campaign_text_bytes())
        .ok_or_else(|| {
            "Base and visuals sidecar combined campaign text overflows byte budget".to_owned()
        })?;
    if campaign_text_bytes > campaign::ACTIVE_CAMPAIGN_TEXT_BYTES {
        return Err("Base and visuals sidecar combined campaign text exceeds 2 MiB budget".into());
    }
    if let (Some(a), Some(b)) = (&base_pkg.audio, &sidecar_pkg.audio) {
        let mut combined = a.clone();
        combined.merge_from(b);
        combined.check_combined_limits(sidecar_pkg.name())?;
    }
    if let (Some(a), Some(b)) = (&base_pkg.strings, &sidecar_pkg.strings) {
        let mut combined = a.clone();
        combined.merge_from(b);
        if combined.len() > strings::MAX_COMBINED_ENTRIES {
            return Err(format!(
                "Base and visuals sidecar combined exceed {} custom strings",
                strings::MAX_COMBINED_ENTRIES
            ));
        }
    }
    let vfx_pixels = base_pkg
        .unique_vfx_pixels()
        .saturating_add(sidecar_pkg.unique_vfx_pixels());
    if vfx_pixels > mod_vfx::MAX_VFX_PIXELS {
        return Err("Base and visuals sidecar combined VFX textures exceed 4M pixel budget".into());
    }
    let tileset_pixels = base_pkg
        .unique_tileset_pixels()
        .saturating_add(sidecar_pkg.unique_tileset_pixels());
    if tileset_pixels > mod_tileset::MAX_TILESET_PIXELS {
        return Err(
            "Base and visuals sidecar combined tileset textures exceed 8M pixel budget".into(),
        );
    }
    Ok(())
}

/// Pack `<dir>/mod.json` verbatim into immutable `<base_zip_out>` (rejecting
/// `client_only`/`vfx`/`tilesets` in `<dir>/mod.json`, `"animations"` in
/// `<dir>/glasnost-art/pack.json`, and any direct or transitive read under
/// case-folded `visuals/`), and if `<dir>/visuals/` declares any visual assets,
/// synthesize and validate `<base>-visuals.zip` before writing either output.
pub fn pack_split_cosmetics(dir: &Path, base_zip_out: &Path) -> Result<Value, String> {
    // 1. Pack base verbatim with `visuals/` reserved at the Source::read boundary.
    let (base_bytes, base_names) = pack_bytes_with_reserved(dir, Some("visuals"))?;
    let base_pkg = ModPackage::standalone(base_bytes)?;
    if base_pkg.is_local_cosmetic_only() {
        return Err(
            "mod.json: --split-cosmetics expects a shared base mod without client_only, vfx or tilesets; move client-only visuals into visuals/"
                .into(),
        );
    }

    // 2. Optionally build & validate client-only sidecar from `<dir>/visuals/`.
    let sidecar = if let Some(visuals_dir) = find_visuals_dir(dir)? {
        if let Some(decl) =
            load_visuals_declaration(&visuals_dir).map_err(|why| format!("visuals/{why}"))?
        {
            let (_sidecar_name, sidecar_id, manifest_bytes) =
                synthesize_sidecar_manifest(&base_pkg, &decl)?;
            let (sidecar_bytes, sidecar_names) =
                pack_bytes_with_manifest(&visuals_dir, &manifest_bytes)
                    .map_err(|why| format!("visuals/{why}"))?;
            let sidecar_pkg = ModPackage::standalone(sidecar_bytes)?;
            if !sidecar_pkg.is_local_cosmetic_only() {
                return Err("Sidecar package must be client-only cosmetic".into());
            }
            validate_pairwise_compatibility(&base_pkg, &sidecar_pkg)?;
            Some((
                sidecar_output_path(base_zip_out),
                sidecar_id,
                sidecar_names,
                sidecar_pkg,
            ))
        } else {
            None
        }
    } else {
        None
    };

    // Fail before writing either file if either destination already exists.
    if base_zip_out.exists() {
        return Err("Cannot create ZIP. Choose a new filename in a writable folder.".into());
    }
    if let Some((ref sidecar_out, _, _, _)) = sidecar
        && sidecar_out.exists()
    {
        return Err(
            "Cannot create visuals ZIP. Choose a new filename in a writable folder.".into(),
        );
    }

    publish_new(base_zip_out, |file| file.write_all(&base_pkg.archive))?;
    let mut report = json!({
        "ok": true,
        "scope": "pack",
        "name": base_pkg.name(),
        "files": base_names,
        "bytes": base_pkg.archive.len()
    });
    if !base_pkg.metadata().is_empty()
        && let (Some(dst), Ok(Value::Object(meta))) = (
            report.as_object_mut(),
            serde_json::to_value(base_pkg.metadata()),
        )
    {
        dst.extend(meta);
    }
    if let Some((sidecar_out, sidecar_id, sidecar_names, sidecar_pkg)) = sidecar {
        publish_new(&sidecar_out, |file| file.write_all(&sidecar_pkg.archive))?;
        report["visuals"] = json!({
            "path": sidecar_out.to_string_lossy(),
            "name": sidecar_pkg.name(),
            "id": sidecar_id,
            "files": sidecar_names,
            "bytes": sidecar_pkg.archive.len()
        });
    }
    Ok(report)
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;
    use crate::art::tests::png;
    use crate::game::mod_package::ModLibrary;

    fn write_file(root: &Path, rel: &str, data: impl AsRef<[u8]>) {
        let p = root.join(rel);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, data).unwrap();
    }

    fn minimal_rules() -> &'static [u8] {
        br#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":4100}}}}"#
    }

    #[test]
    fn split_cosmetics_produces_bit_identical_base_and_rejects_visuals_reads() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write_file(
            &src,
            "mod.json",
            json!({
                "schema": 1,
                "name": "Alpha",
                "id": "alpha",
                "requires": ["core"],
                "options": [{"type":"bool","key":"tide","label":"High tide","default":false}],
                "rules": ["balance.jsonc"]
            })
            .to_string(),
        );
        write_file(&src, "balance.jsonc", minimal_rules());

        // 1. Without visuals/: emits base only (even though `requires: ["core"]` is external!).
        let out1 = tmp.path().join("alpha1.zip");
        let rep1 = pack_split_cosmetics(&src, &out1).unwrap();
        assert!(rep1.get("visuals").is_none());
        let bytes1 = fs::read(&out1).unwrap();

        // 2. Add visuals/ with vfx.json: base bytes remain 100% bit-for-bit identical, sidecar emitted.
        write_file(
            &src,
            "visuals/vfx.json",
            json!({
                "schema": 1,
                "beams": {"ray": {"duration_ms": 150, "color": [255, 100, 0, 255]}}
            })
            .to_string(),
        );
        let out2 = tmp.path().join("alpha2.zip");
        let rep2 = pack_split_cosmetics(&src, &out2).unwrap();
        assert_eq!(fs::read(&out2).unwrap(), bytes1);
        assert_eq!(rep2["visuals"]["id"], json!("alpha-visuals"));
        let sidecar_path = tmp.path().join("alpha2-visuals.zip");
        assert!(sidecar_path.exists());
        let sidecar_pkg = ModPackage::read(&sidecar_path).unwrap();
        assert!(sidecar_pkg.is_local_cosmetic_only());
        assert_eq!(sidecar_pkg.load_after(), &["alpha"]);

        // Pairwise check allowed external `requires: ["core"]` at pack time, while activating
        // {alpha, alpha-visuals} without `core` still fails until `core` is supplied!
        let base_pkg = ModPackage::read(&out2).unwrap();
        assert_eq!(base_pkg.options().len(), 1);
        assert!(sidecar_pkg.options().is_empty());
        let mut lib = ModLibrary::default();
        lib.add(std::sync::Arc::new(base_pkg)).unwrap();
        lib.add(std::sync::Arc::new(sidecar_pkg)).unwrap();
        assert!(lib.resolve().unwrap_err().contains("requires 'core'"));

        // 3. Base referencing Visuals/ (mixed case) is rejected BEFORE writing either output.
        write_file(
            &src,
            "mod.json",
            json!({
                "schema": 1,
                "name": "Alpha",
                "rules": ["balance.jsonc"],
                "vehicle_destroyed": {"file": "Visuals/dust.png", "columns": 1, "rows": 1}
            })
            .to_string(),
        );
        write_file(&src, "visuals/dust.png", png(4, 4, [255; 4]));
        let out3 = tmp.path().join("alpha3.zip");
        let err = pack_split_cosmetics(&src, &out3).unwrap_err();
        assert!(err.contains("visuals/"), "{err}");
        assert!(!out3.exists());
        assert!(!tmp.path().join("alpha3-visuals.zip").exists());
    }

    #[test]
    fn split_base_cannot_load_a_module_from_the_cosmetic_directory() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write_file(&src,"mod.json",json!({
            "schema":1,"name":"Base","id":"base",
            "modules":[{"name":"entry","file":"a.lua"},{"name":"detail","file":"ViSuAlS/detail.lua"}],
            "exports":{"modules":["entry"]}
        }).to_string());
        write_file(&src, "a.lua", "return require('detail')");
        write_file(&src, "visuals/detail.lua", "return true");
        let out = tmp.path().join("base.zip");
        let why = pack_split_cosmetics(&src, &out).unwrap_err();
        assert!(why.contains("visuals/"), "{why}");
        assert!(!out.exists());
    }

    #[test]
    fn split_rejects_duplicate_nested_effect_fields_before_publishing_either_zip() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("src");
        write_file(
            &src,
            "mod.json",
            br#"{"schema":1,"name":"Alpha","rules":["balance.jsonc"]}"#,
        );
        write_file(&src, "balance.jsonc", minimal_rules());
        let visuals = src.join("visuals");
        for file in ["first.png", "second.png"] {
            write_file(&visuals, file, png(4, 4, [255; 4]));
        }
        let out = tmp.path().join("alpha.zip");
        for (fields, path) in [
            (
                r#""vehicle_destroyed":{"file":"first.png","file":"second.png","columns":1,"rows":1}"#,
                "vehicle_destroyed",
            ),
            (
                r#""effects":[{"on":"anim","target":"FIRST","target":"SECOND","file":"first.png","columns":1,"rows":1}]"#,
                "effects 1",
            ),
        ] {
            let ordinary = format!(r#"{{"schema":1,"name":"Alpha","client_only":true,{fields}}}"#);
            let why = pack_bytes_with_manifest(&visuals, ordinary.as_bytes()).unwrap_err();
            assert!(
                why.contains(&format!("mod.json {path}:")) && why.contains("duplicate field"),
                "{why}"
            );

            write_file(&visuals, "manifest.json", format!("{{{fields}}}"));
            let why = pack_split_cosmetics(&src, &out).unwrap_err();
            assert!(
                why.contains(&format!("visuals/manifest.json {path}:"))
                    && why.contains("duplicate field"),
                "{why}"
            );
            assert!(!out.exists());
            assert!(!sidecar_output_path(&out).exists());
        }
    }

    #[test]
    fn sidecar_identity_handles_punctuation_only_name_and_conflicts() {
        let tmp = tempfile::tempdir().unwrap();
        let src = tmp.path().join("punct");
        write_file(
            &src,
            "mod.json",
            json!({
                "schema": 1,
                "name": "---",
                "rules": ["r.jsonc"]
            })
            .to_string(),
        );
        write_file(&src, "r.jsonc", minimal_rules());
        write_file(
            &src,
            "visuals/vfx.json",
            json!({
                "schema": 1,
                "beams": {"ray": {"duration_ms": 150, "color": [255, 255, 255, 255]}}
            })
            .to_string(),
        );
        let out = tmp.path().join("punct.zip");
        let rep = pack_split_cosmetics(&src, &out).unwrap();
        assert_eq!(rep["visuals"]["id"], json!("mod-visuals"));
        let sidecar = ModPackage::read(&tmp.path().join("punct-visuals.zip")).unwrap();
        assert!(sidecar.load_after().is_empty());

        // Base conflicting with `<id>-visuals` advances sidecar id to `<id>-v2`.
        let src2 = tmp.path().join("conf");
        write_file(
            &src2,
            "mod.json",
            json!({
                "schema": 1,
                "name": "Alpha",
                "id": "alpha",
                "conflicts": ["alpha-visuals"],
                "rules": ["r.jsonc"]
            })
            .to_string(),
        );
        write_file(&src2, "r.jsonc", minimal_rules());
        write_file(
            &src2,
            "visuals/vfx.json",
            json!({
                "schema": 1,
                "beams": {"ray": {"duration_ms": 150, "color": [255, 255, 255, 255]}}
            })
            .to_string(),
        );
        let out2 = tmp.path().join("conf.zip");
        let rep2 = pack_split_cosmetics(&src2, &out2).unwrap();
        assert_eq!(rep2["visuals"]["id"], json!("alpha-v2"));
    }
}
