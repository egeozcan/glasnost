//! Build a validated ZIP from the files referenced by a mod manifest.
//! The caller supplies the source folder. The manifest never supplies an
//! operating-system path, and the output is opened only after validation.

pub(super) mod source;
#[cfg(test)]
mod tests;

pub use super::pack_split::pack_split_cosmetics;

use std::fs::File;
use std::io::{Cursor, Write};
use std::path::Path;

use bytes::Bytes;
use glasnost_convert::user_rules;
use serde_json::{Value, json};
use zip::{CompressionMethod, DateTime, ZipWriter, write::SimpleFileOptions};

use super::{Manifest, ModPackage, archive, campaign, layout, parse_named_entries};
use crate::art;
use source::Source;

struct Builder {
    source: Source,
    zip: ZipWriter<Cursor<Vec<u8>>>,
    names: Vec<String>,
    remaining: u64,
}

impl Builder {
    fn add_synthetic(&mut self, name: &str, bytes: &[u8]) -> Result<(), String> {
        archive::key(name)?;
        if self.names.len() == archive::MAX_ENTRIES {
            return Err(format!("Use at most {} ZIP entries", archive::MAX_ENTRIES));
        }
        if self.names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err(format!("Already declared: {name}"));
        }
        if bytes.len() as u64 > archive::MAX_MANIFEST.min(self.remaining) {
            return Err(format!("{name}: exceeds manifest limit"));
        }
        self.remaining -= bytes.len() as u64;
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());
        self.zip
            .start_file(name, options)
            .map_err(|_| format!("Cannot add ZIP entry: {name}"))?;
        self.zip
            .write_all(bytes)
            .map_err(|_| format!("Cannot compress ZIP entry: {name}"))?;
        self.names.push(name.to_owned());
        Ok(())
    }

    fn add(&mut self, name: &str, limit: u64) -> Result<Vec<u8>, String> {
        archive::key(name)?;
        if self.names.len() == archive::MAX_ENTRIES {
            return Err(format!("Use at most {} ZIP entries", archive::MAX_ENTRIES));
        }
        if self.names.iter().any(|n| n.eq_ignore_ascii_case(name)) {
            return Err(format!("Already declared: {name}"));
        }
        let limit = limit.min(archive::MAX_FILE).min(self.remaining);
        let (actual, bytes) = self.source.read(name, limit)?;
        self.remaining -= bytes.len() as u64;
        let options = SimpleFileOptions::default()
            .compression_method(CompressionMethod::Deflated)
            .last_modified_time(DateTime::default());
        self.zip
            .start_file(&actual, options)
            .map_err(|_| format!("Cannot add ZIP entry: {actual}"))?;
        self.zip
            .write_all(&bytes)
            .map_err(|_| format!("Cannot compress ZIP entry: {actual}"))?;
        self.names.push(actual);
        Ok(bytes)
    }

    fn input(&mut self, name: &str, extension: &str, limit: usize) -> Result<usize, String> {
        if !name.to_ascii_lowercase().ends_with(extension) {
            return Err(format!("Expected a {extension} file"));
        }
        Ok(self.add(name, limit as u64)?.len())
    }

    fn art(&mut self, path: &str) -> Result<(), String> {
        if !path.eq_ignore_ascii_case("glasnost-art/pack.json") {
            return Err("Set art to glasnost-art/pack.json".into());
        }
        // The renderer uses short static diagnostics. Keep the specific
        // source name and reason from any failed read for the author.
        let mut failure = None;
        let result = pollster::block_on(Box::pin(art::stage_files(&mut |name, limit| {
            if !art::resource_name(name) {
                return Err("Invalid art file name");
            }
            self.add(&format!("{}/{name}", art::DIRECTORY), limit)
                .map_err(|why| {
                    failure = Some(why);
                    "Cannot read the art file"
                })
        })));
        result.map_err(|why| failure.unwrap_or(why))
    }

    fn collect(&mut self, synthetic_manifest: Option<&[u8]>) -> Result<(), String> {
        let bytes = if let Some(raw) = synthetic_manifest {
            self.add_synthetic("mod.json", raw)?;
            raw.to_vec()
        } else {
            self.add("mod.json", archive::MAX_MANIFEST)?
        };
        let (m, declarations) = Manifest::parse(&bytes, None)?;
        // Match the demo writers' category order. Never use directory order
        // or host timestamps, so rebuilding from the same files is stable.
        let mut rules = user_rules::MAX_BYTES;
        for path in m
            .rules
            .iter()
            .chain(declarations.export_rules.iter().map(|rule| &rule.file))
        {
            rules -= self.input(path, ".jsonc", rules)?;
        }
        let lua = glasnost_ai::lua::SOURCE_LIMIT;
        if let Some(path) = m.ai {
            self.input(&path, ".lua", lua)?;
        }
        for ai in parse_named_entries(m.ais, "ai", 0)? {
            self.input(&ai.file, ".lua", lua)?;
        }
        for design in parse_named_entries(m.generators, "generator", 0)? {
            self.input(&design.file, ".lua", lua)?;
        }
        let mut maps = layout::MAP_BUDGET;
        for map in parse_named_entries(m.maps, "map", 0)? {
            maps -= self.input(&map.file, ".map", layout::MAX_MAP.min(maps))?;
        }
        for script in m.parsed_scripts {
            self.input(&script.file, ".lua", lua)?;
        }
        // Only local modules name files. Imports are resolved from the
        // selected provider ZIPs, never from this directory (design #636).
        let mut module_bytes = 512 * 1024;
        for module in declarations.modules {
            module_bytes -= self.input(&module.file, ".lua", lua.min(module_bytes))?;
        }
        let mut packed_effects: std::collections::BTreeMap<String, usize> =
            std::collections::BTreeMap::new();
        let has_vehicle_destroyed = m.vehicle_destroyed.is_some();
        if let Some(raw) = m.vehicle_destroyed {
            let grid = super::effect_grid(&raw)?;
            let max_bytes = grid
                .max_bytes()
                .map_err(|why| format!("vehicle_destroyed: {why}"))?;
            let key = archive::key(&grid.file)?;
            let len = self.input(&grid.file, ".png", max_bytes)?;
            packed_effects.insert(key, len);
        }
        for (i, (_, grid)) in super::parse_effect_specs(&m.effects, has_vehicle_destroyed)?
            .into_iter()
            .enumerate()
        {
            let max_bytes = grid
                .max_bytes()
                .map_err(|why| format!("effects {}: {why}", i + 1))?;
            let key = archive::key(&grid.file)?;
            if let Some(&len) = packed_effects.get(&key) {
                if len > max_bytes {
                    return Err(format!(
                        "effects {}: {} exceeds {max_bytes} bytes",
                        i + 1,
                        grid.file
                    ));
                }
            } else {
                let len = self.input(&grid.file, ".png", max_bytes)?;
                packed_effects.insert(key, len);
            }
        }
        // Exported sheets are separate archive inputs. Only active effect
        // hooks may share a local PNG, as in the archive loader.
        for (name, grid) in declarations.export_assets {
            let limit = grid
                .max_bytes()
                .map_err(|why| format!("exports.assets {name}: {why}"))?;
            self.input(&grid.file, ".png", limit)?;
        }
        if let Some(path) = m.art {
            self.art(&path)?;
        }
        if let Some(path) = m.strings {
            self.input(&path, ".json", super::strings::MAX_BYTES)?;
        }
        let mut audio_budget = super::mod_audio::MAX_AUDIO_BYTES;
        if let Some(path) = m.audio {
            if !path.to_ascii_lowercase().ends_with(".json") {
                return Err("Expected a .json file".into());
            }
            let manifest_bytes = self.add(&path, super::mod_audio::MAX_MANIFEST_BYTES as u64)?;
            let refs = super::mod_audio::referenced_files(&manifest_bytes)
                .map_err(|why| format!("Audio: {why}"))?;
            for (file_path, requires_wav) in refs {
                let lower = file_path.to_ascii_lowercase();
                if requires_wav {
                    if !lower.ends_with(".wav") {
                        return Err(format!("Audio: expected a .wav file: {file_path}"));
                    }
                } else if !lower.ends_with(".wav") && !lower.ends_with(".aud") {
                    return Err(format!("Audio: expected a .wav or .aud file: {file_path}"));
                }
                let limit = super::mod_audio::MAX_FILE_BYTES.min(audio_budget);
                let data = self.add(&file_path, limit as u64)?;
                audio_budget -= data.len();
            }
        }
        if let Some(camp) = m.campaign {
            let mut text_budget = campaign::MAX_CAMPAIGN_TEXT_BYTES;
            for loc in &camp.locales {
                let len = self.input(
                    &loc.file,
                    ".json",
                    campaign::MAX_LOCALE_BYTES.min(text_budget),
                )?;
                text_budget -= len;
            }
            for art_entry in &camp.art {
                self.input(&art_entry.file, ".png", campaign::MAX_ART_FILE_BYTES)?;
            }
            for cue in &camp.cues {
                let len = self.input(
                    &cue.file,
                    ".wav",
                    campaign::MAX_CUE_FILE_BYTES.min(audio_budget),
                )?;
                audio_budget -= len;
            }
            for mission in &camp.missions {
                let len = self.input(
                    &mission.scenario,
                    ".json",
                    campaign::MAX_SCENARIO_BYTES.min(text_budget),
                )?;
                text_budget -= len;
            }
        }
        if let Some(path) = m.vfx {
            if !path.to_ascii_lowercase().ends_with(".json") {
                return Err("Expected a .json file".into());
            }
            let manifest_bytes = self.add(&path, super::mod_vfx::MAX_MANIFEST_BYTES as u64)?;
            let refs = super::mod_vfx::referenced_files_with_limits(&manifest_bytes)
                .map_err(|why| format!("VFX: {why}"))?;
            for (file_path, max_bytes) in refs {
                self.add(&file_path, max_bytes as u64)?;
            }
        }
        if let Some(path) = m.tilesets {
            if !path.to_ascii_lowercase().ends_with(".json") {
                return Err("Expected a .json file".into());
            }
            let manifest_bytes = self.add(&path, super::mod_tileset::MAX_MANIFEST_BYTES as u64)?;
            let refs = super::mod_tileset::referenced_files_with_limits(&manifest_bytes)
                .map_err(|why| format!("Tilesets: {why}"))?;
            for (file_path, max_bytes) in refs {
                self.add(&file_path, max_bytes as u64)?;
            }
        }
        Ok(())
    }
}

/// Pack a mod directory into deterministic ZIP bytes in memory, returning the
/// archive bytes and the ordered list of archived member names.
///
/// Reuses the same symlink, traversal, extension, and size budget checks as
/// [`pack`] without touching temporary files on disk.
pub fn pack_bytes(dir: &Path) -> Result<(Bytes, Vec<String>), String> {
    pack_bytes_with_reserved(dir, None)
}

pub(super) fn pack_bytes_with_reserved(
    dir: &Path,
    reserved_top_dir: Option<&'static str>,
) -> Result<(Bytes, Vec<String>), String> {
    let mut builder = Builder {
        source: Source::with_reserved_top_dir(dir, reserved_top_dir)?,
        zip: ZipWriter::new(Cursor::new(Vec::new())),
        names: Vec::new(),
        remaining: archive::MAX_BYTES as u64,
    };
    builder.collect(None)?;
    let bytes = builder
        .zip
        .finish()
        .map_err(|_| "Cannot finish ZIP")?
        .into_inner();
    Ok((Bytes::from(bytes), builder.names))
}

pub(super) fn pack_bytes_with_manifest(
    dir: &Path,
    manifest_bytes: &[u8],
) -> Result<(Bytes, Vec<String>), String> {
    let mut builder = Builder {
        source: Source::new(dir)?,
        zip: ZipWriter::new(Cursor::new(Vec::new())),
        names: Vec::new(),
        remaining: archive::MAX_BYTES as u64,
    };
    builder.collect(Some(manifest_bytes))?;
    let bytes = builder
        .zip
        .finish()
        .map_err(|_| "Cannot finish ZIP")?
        .into_inner();
    Ok((Bytes::from(bytes), builder.names))
}

/// Build a new ZIP and report its ordered list of members. A successful
/// package still needs a skirmish check against the author's intended base.
pub fn pack(dir: &Path, output: &Path) -> Result<Value, String> {
    let (bytes, names) = pack_bytes(dir)?;
    let package = ModPackage::standalone(bytes)?;
    publish_new(output, |file| file.write_all(&package.archive))?;
    let mut report = json!({
        "ok": true,
        "scope": "pack",
        "name": package.name(),
        "files": names,
        "bytes": package.archive.len()
    });
    if !package.metadata().is_empty()
        && let (Some(dst), Ok(Value::Object(meta))) = (
            report.as_object_mut(),
            serde_json::to_value(package.metadata()),
        )
    {
        dst.extend(meta);
    }
    Ok(report)
}

// A full disk or interrupted write must not leave a partial ZIP under the
// requested name. Persist without replacing any file created in the meantime.
pub(super) fn publish_new(
    output: &Path,
    write: impl FnOnce(&mut File) -> std::io::Result<()>,
) -> Result<(), String> {
    let dir = output
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let create = "Cannot create ZIP. Choose a new filename in a writable folder.";
    let mut stage = tempfile::NamedTempFile::new_in(dir).map_err(|_| create)?;
    write(stage.as_file_mut())
        .and_then(|_| stage.as_file().sync_all())
        .map_err(|_| "Cannot write ZIP. Check available disk space.")?;
    stage.persist_noclobber(output).map_err(|_| create)?;
    Ok(())
}
