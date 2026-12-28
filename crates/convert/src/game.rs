//! Everything a game on one map needs from the install: the rules import
//! with the map as its map layer (S-0006), the resolved typed ruleset, the
//! theater's tile catalogue (S-0010 claims 1 to 5) and the decoded map
//! (S-0009). Shared by the map viewer and the headless runner.

use std::collections::BTreeMap;

use glasnost_ini::Document;
use glasnost_map::Map;
use glasnost_map::terrain::TileCatalogue;
use glasnost_rules::layers::Layers;
use glasnost_rules::{ResolveOptions, Resolved};
use glasnost_vfs::Vfs;
use glasnost_vfs::theater::Theater;

use crate::inputs::{InputFile, Parsed};
use crate::map::{DecodeContext, Decoded, decode, theater_of, to_vfs_theater};
use crate::theater::{Catalogue, data_file_names};
use crate::user_rules::RuleFiles;
use crate::{Import, ImportOptions};

/// Options controlling optional work during [`load_with`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LoadOptions {
    /// Build value provenance, coverage rows, keep `import.tree` intact and
    /// compute `render_rules_hash` (needed for `rules explain`, viewer
    /// inspection and digest verification; off for live play where the
    /// resolved tree is reused directly). Defaults to `true`.
    pub diagnostics: bool,
    /// Cache up to 8 MiB of complete plain tile files with readable headers
    /// while building the catalogue. The viewer fetches uncached files on demand.
    pub retain_tile_files: bool,
}

impl Default for LoadOptions {
    fn default() -> Self {
        Self {
            diagnostics: true,
            retain_tile_files: false,
        }
    }
}

impl LoadOptions {
    /// Fast options for starting a live match: skips diagnostic-only
    /// provenance, coverage rows and `render_rules_hash`, avoids cloning
    /// `import.tree` into `resolve_ruleset_with` (moving it into
    /// `GameInputs::resolved.tree`), and enables the bounded tile cache
    /// for scene asset loading.
    pub const fn for_play() -> Self {
        Self {
            diagnostics: false,
            retain_tile_files: true,
        }
    }
}

/// Output of [`load_with`]: [`GameInputs`] plus the already-parsed map
/// document and any retained tile file bytes.
pub struct LoadedGame {
    /// The game inputs.
    pub inputs: GameInputs,
    /// The map file's parsed INI document, reused so callers do not parse the
    /// map a second time.
    pub map_doc: Document,
    /// Complete plain tile files cached during catalogue construction, keyed
    /// by upper-case file name. This may contain a subset of the files read
    /// and is empty unless [`LoadOptions::retain_tile_files`] is set.
    pub retained_tiles: BTreeMap<Vec<u8>, Vec<u8>>,
}

/// A map's game inputs.
pub struct GameInputs {
    /// The decoded map.
    pub map: Map,
    /// Importer warnings about the map file.
    pub map_warnings: Vec<String>,
    /// The rules import with the map layer.
    pub import: Import,
    /// The resolved ruleset, or why it could not be resolved.
    pub resolved: Result<Resolved, String>,
    /// The theater's catalogue (tilesets, roles, tile files).
    pub catalogue: Catalogue,
    /// The simulation's tile catalogue (terrain and slope codes), when the
    /// theater data file was found.
    pub tiles: Option<TileCatalogue>,
    /// Problems: import errors, a missing theater data file, catalogue
    /// warnings.
    pub problems: Vec<String>,
}

async fn read_named(vfs: &Vfs, name: &str) -> Option<Vec<u8>> {
    let r = vfs.resolve(name)?;
    vfs.read_resolved(&r).await.ok()
}

/// Loads the game inputs of `bytes` (a map file found at `origin`) from the
/// install mounted in `vfs`, whose search order is built, with our own patch
/// layers `layers` after the converted tree ([`Layers::REFERENCE`]: none,
/// the reference ruleset; M8 step C7).
///
/// Preserves full diagnostic outputs (`provenance`, `coverage`, `import.tree`
/// and `render_rules_hash`); callers that skip diagnostics or want the parsed
/// map document and retained tile bytes use [`load_with`].
pub async fn load(vfs: &mut Vfs, bytes: Vec<u8>, origin: String, layers: Layers) -> GameInputs {
    load_with(vfs, bytes, origin, layers, LoadOptions::default())
        .await
        .inputs
}

/// [`load`] with explicit [`LoadOptions`], also returning the parsed map
/// document and any cached tile files.
pub async fn load_with(
    vfs: &mut Vfs,
    bytes: Vec<u8>,
    origin: String,
    layers: Layers,
    load_options: LoadOptions,
) -> LoadedGame {
    load_with_rules(
        vfs,
        bytes,
        origin,
        layers,
        load_options,
        &RuleFiles::default(),
    )
    .await
}

/// As [`load_with`], applying the selected rules after the map and play fixes.
pub async fn load_with_rules(
    vfs: &mut Vfs,
    bytes: Vec<u8>,
    origin: String,
    layers: Layers,
    load_options: LoadOptions,
    files: &RuleFiles,
) -> LoadedGame {
    let mut problems = Vec::new();
    // design: perf (#570): the theater, last rules layer and decoder use
    // the same document. Only the final decode needs to expand the packs.
    let file = InputFile {
        name: "map".into(),
        origin,
        bytes,
    };
    let mut options = ImportOptions {
        diagnostics: load_options.diagnostics,
        ..Default::default()
    };
    let parsed = Parsed::new(&file, options.ini);
    let theater: Theater = to_vfs_theater(theater_of(&parsed.doc));
    options.theater = Some(theater);
    let (mut import, doc) = crate::import_with_map(vfs, &options, Some(parsed)).await;
    drop(file);
    problems.extend(import.errors.iter().cloned());
    let resolved = files.resolve_import(
        &mut import,
        layers,
        ResolveOptions {
            render_rules_hash: load_options.diagnostics,
        },
        load_options.diagnostics,
    );
    let mut catalogue = Catalogue::default();
    let mut tiles = None;
    let mut retained_tiles = BTreeMap::new();
    // spec: S-0010 claim 1 (the theater data file, by table T)
    for name in data_file_names(theater) {
        if let Some(b) = read_named(vfs, &name).await {
            let tdoc = Document::parse(&b, Default::default(), &mut Vec::new());
            catalogue = Catalogue::read(&tdoc, theater);
            problems.extend(catalogue.warnings.iter().cloned());
            let (t, warnings, retained) = if load_options.retain_tile_files {
                catalogue.tile_catalogue_from_retaining(vfs).await
            } else {
                let (t, w) = catalogue.tile_catalogue_from(vfs).await;
                (t, w, BTreeMap::new())
            };
            problems.extend(warnings);
            tiles = Some(t);
            retained_tiles = retained;
            break;
        }
    }
    if tiles.is_none() {
        problems.push("the theater's data file was not found: no terrain".into());
    }
    let Decoded { map, warnings } = decode(
        &doc,
        &DecodeContext {
            catalogue: Some(&catalogue),
            ..Default::default()
        },
    );
    let map_warnings = warnings
        .iter()
        .map(|w| match w.line {
            Some(l) => format!("line {l}: {}", w.text),
            None => w.text.clone(),
        })
        .collect();
    LoadedGame {
        inputs: GameInputs {
            map,
            map_warnings,
            import,
            resolved,
            catalogue,
            tiles,
            problems,
        },
        map_doc: doc,
        retained_tiles,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A synthetic map with no install behind it: the converted tree is
    /// empty, so the rules are our schema's defaults.
    const MAP: &[u8] = b"[Map]\nTheater=TEMPERATE\nSize=0,0,4,4\nLocalSize=0,0,4,4\n";

    /// The loader resolves the rules with the layers asked for (M8 step
    /// C7): none gives the defaults; the play-fixes layer turns its
    /// switches off and changes the rules hash.
    #[test]
    fn the_rules_take_the_layers_asked_for() {
        let load_with = |layers| {
            pollster::block_on(load(
                &mut Vfs::default(),
                MAP.to_vec(),
                "synthetic".into(),
                layers,
            ))
            .resolved
            .expect("the rules resolve")
        };
        let plain = load_with(Layers::REFERENCE);
        let fixed = load_with(Layers::PLAY_FIXES);
        assert_eq!(plain.ruleset.globals.quirks, Default::default());
        assert_eq!(
            fixed.ruleset.globals.quirks,
            Layers::PLAY_FIXES.apply_quirks(Default::default()).unwrap()
        );
        assert_ne!(plain.sim_rules_hash, fixed.sim_rules_hash);
        assert_eq!(
            plain.sim_rules_hash,
            load_with(Layers::REFERENCE).sim_rules_hash
        );
    }
}
