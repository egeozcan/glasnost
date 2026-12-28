//! Converter from the user's install to our own formats (PLAN.md 4.3, 4.6).
//!
//! **Milestone M1** fills the rules side:
//!
//! - [`inputs`]: which copies of the rules, art and game-mode files are used
//!   (S-0005), the databases the game cannot start without, and the
//!   language rules file's integrity digest;
//! - [`layers`]: the rules layers of one game applied in order, with type
//!   registration (S-0004) and per-key layering (S-0006), colour
//!   definitions (S-0103 claim 5) and the colour-adjustment table;
//! - [`emit`]: the converted tree in schema 1 of `glasnost_rules`, with the
//!   history of every value for `rules explain`;
//! - [`coverage`] builds `coverage.csv`.
//!
//! **Milestone M2** adds map conversion. Conversion runs locally on the
//! user's machine; its output is never committed.

pub mod art;
pub mod coverage;
pub mod emit;
pub mod find;
pub mod game;
pub mod inputs;
pub mod kinds;
pub mod layers;
pub mod map;
pub mod modes;
pub mod names;
pub mod refs;
pub mod sim;
pub mod theater;
pub mod turrets;
pub mod user_rules;

#[cfg(test)]
mod pipeline_tests;
#[cfg(test)]
mod test_support;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod turrets_tests;

#[cfg(test)]
mod refs_tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex};

use glasnost_ini::{Document, Quirks as IniQuirks};
use glasnost_rules::jsonc::Node;
use glasnost_rules::resolve::Provenance;
use glasnost_vfs::Vfs;
use glasnost_vfs::theater::Theater;

use inputs::{DigestCheck, InputFile, Inputs, Parsed};
use layers::{GameKind, Layer, LayerQuirks, Outcome, Role, Warning};

/// What to import.
#[derive(Clone, Debug)]
pub struct ImportOptions {
    /// Kind of game: decides the game-mode layer and the side order.
    pub game: GameKind,
    /// The game-mode file, named directly. Without one a skirmish plays
    /// the mode `mode` picks from the mode list (S-0006 claim 13).
    pub mode_file: Option<String>,
    /// Which listed mode a skirmish plays when no game-mode file is named
    /// (S-0006 claim 13).
    pub mode: modes::ModeChoice,
    /// The map layer, if any.
    pub map: Option<InputFile>,
    /// Theater for art lookup.
    pub theater: Option<Theater>,
    /// INI quirk switches (S-0001, S-0002, S-0003).
    pub ini: IniQuirks,
    /// Registration and layering quirk switches.
    pub quirks: LayerQuirks,
    /// Art lookup quirk switches (S-0007).
    pub art: art::ArtQuirks,
    /// Quirk switches of the typed simulation fields (S-0308, S-0309).
    pub sim: sim::SimQuirks,
    /// The local player's country, which picks the side group mounted for
    /// art lookup (S-0005 claim 13a). Default: the first country that has
    /// a side.
    pub country: Option<String>,
    /// Whether to record per-value provenance and build `coverage.csv` rows
    /// (needed for `rules explain`, viewer diagnostics and CLI reports).
    /// Defaults to `true`.
    pub diagnostics: bool,
}

impl Default for ImportOptions {
    fn default() -> Self {
        Self {
            game: Default::default(),
            mode_file: None,
            mode: Default::default(),
            map: None,
            theater: None,
            ini: Default::default(),
            quirks: Default::default(),
            art: Default::default(),
            sim: Default::default(),
            country: None,
            diagnostics: true,
        }
    }
}

#[derive(Clone, Debug)]
struct CachedArtDoc {
    doc: Arc<Document>,
    // Callers can edit art_file.bytes in place. Keep the exact input of
    // this parse, sharing its immutable snapshot across Import clones.
    bytes: Arc<[u8]>,
}

/// Interior-mutable cache of the parsed art document under default INI quirks.
/// Keeps `Import: Clone + Debug + Send + Sync` while updating the cache if
/// `Import::art_file` is mutated or replaced, or if the import used non-default
/// INI quirks.
struct ArtDocCache(Mutex<Option<CachedArtDoc>>);

impl ArtDocCache {
    fn new(initial: Option<CachedArtDoc>) -> Self {
        Self(Mutex::new(initial))
    }

    fn get(&self) -> Option<CachedArtDoc> {
        self.0.lock().ok().and_then(|g| g.clone())
    }

    fn set(&self, entry: Option<CachedArtDoc>) {
        if let Ok(mut g) = self.0.lock() {
            *g = entry;
        }
    }
}

impl Clone for ArtDocCache {
    fn clone(&self) -> Self {
        Self::new(self.get())
    }
}

impl std::fmt::Debug for ArtDocCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("ArtDocCache").field(&self.get()).finish()
    }
}

// Exact imported gameplay IDs for copies retaining an unresolved link.
type LegacySources = BTreeMap<String, BTreeMap<String, String>>;

// Exact registry key for export, and the original section name for rendering.
#[derive(Clone, Debug)]
struct ArtSource {
    id: String,
    name: Vec<u8>,
}

/// The result of an import.
#[derive(Clone, Debug)]
pub struct Import {
    /// The layered data.
    pub outcome: Outcome,
    /// The converted tree (schema 1).
    pub tree: Node,
    /// History of every value in the tree.
    pub provenance: Provenance,
    /// Coverage rows of the base rules and the art database.
    pub coverage: Vec<coverage::Row>,
    /// Errors: conditions under which the original would not start.
    pub errors: Vec<String>,
    /// Importer warnings, with file and line.
    pub warnings: Vec<Warning>,
    /// Each type's art for the import's theater (S-0007), by kind and
    /// registration index; empty without a theater.
    pub arts: std::collections::BTreeMap<(kinds::Kind, usize), art::TypeArt>,
    /// Pack identities for aliased media. The registry always holds the
    /// gameplay name used for map placements and type lookups.
    art_sources: BTreeMap<(kinds::Kind, usize), ArtSource>,
    legacy_sources: LegacySources,
    /// Resource sprite runs in gameplay registration order for a custom
    /// game. With no rules files the viewer uses the imported INI history.
    pub resource_runs: Option<Vec<Option<[i32; 3]>>>,
    /// Effective overlay types for sprite loading and drawing in a custom
    /// match. Indexed by map cell overlay, empty for an unmodified import.
    pub overlay_types: Vec<glasnost_rules::sim::OverlayType>,
    /// The art database as read, for the art keys the renderer reads.
    pub art_file: Option<InputFile>,
    /// Cached parse of `art_file` under default INI quirks, reused by
    /// renderers and loaders and refreshed if `art_file` changes.
    art_doc: ArtDocCache,
    /// Each vehicle type's turret table (S-0105 Terms, claim 43 and Import
    /// mapping), by registration index, as
    /// `quirks.turret_table_fixed_type_only` gives it; a type left out has
    /// an all-*none* table.
    pub turret_tables: std::collections::BTreeMap<usize, turrets::TurretTable>,
}

impl Import {
    /// The original type behind a custom ID, if it has a different name.
    fn art_alias(&self, kind: kinds::Kind, index: usize) -> Option<&[u8]> {
        self.art_sources
            .get(&(kind, index))
            .map(|source| source.name.as_slice())
    }

    /// The sidebar image of a superweapon's pack alias, defaulting
    /// to the aliased section name (S-0007 claim 31).
    pub fn superweapon_alias_icon(&self, index: usize) -> Option<&[u8]> {
        let kind = kinds::Kind::Superweapons;
        let name = self.art_alias(kind, index)?;
        let record = self.outcome.registries.get(&kind)?.get(index)?;
        Some(
            record
                .keys
                .get(&b"SidebarImage"[..])
                .and_then(|state| state.value.as_deref())
                .unwrap_or(name),
        )
    }

    /// The pack's own section name, which can differ from both the
    /// gameplay ID and the image name (S-0007, S-0105 and S-0108).
    pub fn art_name(&self, kind: kinds::Kind, index: usize) -> Option<&[u8]> {
        if let Some(name) = self.art_alias(kind, index) {
            return Some(name);
        }
        Some(&self.outcome.registries.get(&kind)?.get(index)?.name)
    }

    /// The art database as a parsed [`Document`] under default INI quirks
    /// (empty when no art file was read). Reuses the cached document unless
    /// [`Import::art_file`] was modified or replaced, in which case the new
    /// parse is cached for subsequent calls.
    pub fn art_document(&self) -> Arc<Document> {
        let Some(f) = &self.art_file else {
            return Arc::new(Document::empty(IniQuirks::default()));
        };
        if let Some(cached) = self.art_doc.get()
            && cached.bytes.as_ref() == f.bytes.as_slice()
        {
            return cached.doc;
        }
        let doc = Arc::new(Document::parse(
            &f.bytes,
            IniQuirks::default(),
            &mut Vec::new(),
        ));
        self.art_doc.set(Some(CachedArtDoc {
            doc: Arc::clone(&doc),
            bytes: Arc::from(f.bytes.as_slice()),
        }));
        doc
    }

    /// Replaces [`Import::art_file`] and clears any cached parsed document.
    pub fn set_art_file(&mut self, file: Option<InputFile>) {
        self.art_file = file;
        self.art_doc.set(None);
    }
}

/// Imports the rules and art of the install mounted in `vfs`, whose search
/// order must already be built (`Vfs::mount_startup`). With a theater, the
/// game's per-game archives are mounted (S-0005 claim 13) and every type's
/// art is looked up (S-0007); the loading archives are released afterwards.
pub async fn import(vfs: &mut Vfs, options: &ImportOptions) -> Import {
    let map = options.map.as_ref().map(|f| Parsed::new(f, options.ini));
    import_with_map(vfs, options, map).await.0
}

/// Borrow the map bytes for the import record and give the last layer's
/// document back to the game loader for decoding (design: perf #570).
async fn import_with_map(
    vfs: &mut Vfs,
    options: &ImportOptions,
    map: Option<Parsed<&InputFile>>,
) -> (Import, Document) {
    let (mode_name, mode_warnings) = mode_file(vfs, options).await;
    let (mut inputs, art) = inputs::read_with_art(vfs, mode_name.as_deref(), options.ini).await;
    inputs.mode_name = mode_name;
    inputs.mode_warnings = mode_warnings;
    let Prepared {
        mut import,
        map,
        art,
    } = prepare(&inputs, options, map, art);
    drop(inputs);
    let notes = match options.theater {
        Some(theater) => Some(look_up_art(vfs, options, theater, &mut import, &art).await),
        None => None,
    };
    attach_sim(&mut import, options, &art, notes);
    (import, map)
}

/// The game-mode file of the import: the one the options name, or for a
/// skirmish the file of the mode the mode list gives (S-0006 claim 13),
/// with the mode list's warnings.
async fn mode_file(vfs: &Vfs, options: &ImportOptions) -> (Option<String>, Vec<Warning>) {
    if options.mode_file.is_some() || options.game != GameKind::Skirmish {
        return (options.mode_file.clone(), Vec::new());
    }
    mode_from_list(inputs::read(vfs, modes::MODE_LIST).await.as_ref(), options)
}

/// The game-mode file a skirmish plays from the mode list `list` (S-0006
/// claim 13), with the mode list's warnings.
pub fn mode_from_list(
    list: Option<&InputFile>,
    options: &ImportOptions,
) -> (Option<String>, Vec<Warning>) {
    let mut warnings = Vec::new();
    let Some(f) = list else {
        warnings.push(Warning {
            file: modes::MODE_LIST.into(),
            line: 0,
            message: "the mode list cannot be resolved, so no mode is listed; the game-mode layer is empty (S-0006 claim 13)".into(),
        });
        return (None, warnings);
    };
    let doc = inputs::parse(f, options.ini, &mut Vec::new());
    let (list, notes) = modes::read(&doc);
    for (line, message) in notes {
        warnings.push(Warning {
            file: f.label(),
            line,
            message,
        });
    }
    let Some(i) = modes::select(&list, options.mode, options.quirks.mode_number_first_wins) else {
        warnings.push(Warning {
            file: f.label(),
            line: 0,
            message: "the mode list lists no mode; the game-mode layer is empty (S-0006 claim 13)"
                .into(),
        });
        return (None, warnings);
    };
    (Some(list[i].file_name()), warnings)
}

/// Answers art file questions through the game's search order.
struct VfsFiles<'a> {
    vfs: &'a Vfs,
    /// Validity of model and motion files read so far; names not in the
    /// map count as valid and are recorded in `asked`.
    valid: std::collections::BTreeMap<Vec<u8>, bool>,
    asked: std::cell::RefCell<std::collections::BTreeSet<Vec<u8>>>,
}

impl art::ArtFiles for VfsFiles<'_> {
    fn exists(&self, name: &[u8]) -> bool {
        self.vfs.resolve_bytes(name).is_some()
    }

    fn valid(&self, name: &[u8]) -> bool {
        match self.valid.get(name) {
            Some(v) => *v,
            None => {
                self.asked.borrow_mut().insert(name.to_vec());
                true
            }
        }
    }
}

async fn look_up_art(
    vfs: &mut Vfs,
    options: &ImportOptions,
    theater: Theater,
    import: &mut Import,
    art_doc: &Document,
) -> Vec<Warning> {
    let countries = &import.outcome.registries[&kinds::Kind::Countries];
    let chosen = options.country.as_ref().and_then(|c| {
        countries
            .iter()
            .find(|t| t.name.eq_ignore_ascii_case(c.as_bytes()))
    });
    let side = chosen
        .or_else(|| countries.iter().find(|t| t.side.is_some()))
        .and_then(|t| t.side)
        .map(|s| s as u32);
    // spec: S-0005 claim 13 (the per-game archives: loading, theater and side groups)
    let game = vfs.mount_game(theater, side).await;
    if game.never_reaches_play {
        import.errors.push(
            "the local player's side archive cannot be resolved: the game never reaches play \
             (S-0005 claims 13a and 16)"
                .into(),
        );
    }
    // First pass: which model and motion files are asked for.
    let mut files = VfsFiles {
        vfs,
        valid: Default::default(),
        asked: Default::default(),
    };
    let _ = art::lookup(&import.outcome, art_doc, theater, &files, &options.art);
    let asked = files.asked.take();
    // design: perf (#572): retain the section count by exact model name so
    // voxel animations can reuse the validation done for the first pass.
    let mut models = BTreeMap::new();
    let mut requests = Vec::new();
    for name in asked {
        if let Some(file) = vfs.resolve_bytes(&name) {
            requests.push((name, file));
        } else {
            files.valid.insert(name, false);
        }
    }
    vfs.visit_resolved(requests, |name, result| {
        let valid = match result {
            Ok(bytes) if name.to_ascii_lowercase().ends_with(b".vxl") => {
                let limbs = glasnost_fmt::vxl::Vxl::validate_limb_count(&bytes).ok();
                models.insert(name.clone(), limbs);
                limbs.is_some()
            }
            Ok(bytes) => glasnost_fmt::hva::Hva::parse(&bytes).is_ok(),
            Err(_) => false,
        };
        files.valid.insert(name, valid);
    })
    .await;
    // Second pass with the files' validity known.
    let (mut arts, notes) = art::lookup(&import.outcome, art_doc, theater, &files, &options.art);
    // design: perf (#572): each sprite's frame count and canvas height, by
    // file name. Probes can include pixel bytes, but only headers are parsed.
    let mut wanted_sprites: BTreeSet<Vec<u8>> = BTreeSet::new();
    for a in arts.values() {
        if let Some(f) = a.building_sprites.get("buildup") {
            wanted_sprites.insert(f.clone());
        }
        if let Some(f) = a.middle_sprite.as_ref() {
            wanted_sprites.insert(f.clone());
        }
        if let Some(f) = a.sprite.as_ref() {
            wanted_sprites.insert(f.clone());
        }
    }
    let sprites = load_sprite_facts(vfs, wanted_sprites).await;
    // spec: S-0108 claim 5 (the construction range is set when the build-up sprite is loaded: n = ⌊N_b / 2⌋ from its image-frame count)
    for a in arts.values_mut() {
        let Some(f) = a.building_sprites.get("buildup") else {
            continue;
        };
        if let Some((frames, _)) = sprites.get(f).copied().flatten() {
            a.buildup_frames = Some(frames);
        }
    }
    // spec: S-0109 claim 25 (μ = ⌊n / 2⌋ from the image-frame count n of the sprite of the last sprite-found moment)
    for a in arts.values_mut() {
        let Some(f) = a.middle_sprite.as_ref() else {
            continue;
        };
        if let Some((frames, _)) = sprites.get(f).copied().flatten() {
            a.middle_sprite_frames = Some(frames);
        }
    }
    // spec: S-0513 claim 46 and F4 (the animation's current image: its frame count F and its header's canvas height H, not a frame's stored rectangle)
    for a in arts.values_mut() {
        let Some(f) = a.sprite.as_ref() else {
            continue;
        };
        if let Some((frames, height)) = sprites.get(f).copied().flatten() {
            a.sprite_frames = Some(frames);
            a.sprite_height = Some(height);
        }
    }
    // spec: S-0317 claim 23 (a piece draws one section of its own model; the importer warns for an index outside the model's sections)
    let mut missing_voxels: BTreeSet<Vec<u8>> = BTreeSet::new();
    for ((kind, _), a) in &arts {
        if *kind == kinds::Kind::VoxelAnimations
            && let Some(f) = a.voxels.get("body")
            && !models.contains_key(f)
        {
            missing_voxels.insert(f.clone());
        }
    }
    let requests = missing_voxels.into_iter().filter_map(|name| {
        let file = vfs.resolve_bytes(&name)?;
        Some((name, file))
    });
    vfs.visit_resolved(requests, |name, result| {
        let limbs = result
            .ok()
            .and_then(|b| glasnost_fmt::vxl::Vxl::validate_limb_count(&b).ok());
        models.insert(name, limbs);
    })
    .await;
    for ((kind, _), a) in arts.iter_mut() {
        if *kind != kinds::Kind::VoxelAnimations {
            continue;
        }
        if let Some(f) = a.voxels.get("body")
            && let Some(Some(n)) = models.get(f)
        {
            a.voxel_sections = Some(*n);
        }
    }
    // spec: S-0005 claim 13 (the loading archives are released before play)
    vfs.finish_loading();
    let in_play = |n: &[u8]| vfs.resolve_bytes(n).is_some();
    art::note_vanishing_sprites(&mut arts, &in_play, &options.art);
    emit::attach_art_with(
        &mut import.tree,
        &mut import.provenance,
        &import.outcome,
        &arts,
        theater,
        options.diagnostics,
    );
    import.arts = arts;
    let art_label = import
        .art_file
        .as_ref()
        .map_or_else(|| inputs::ART.to_owned(), InputFile::label);
    notes
        .into_iter()
        .map(|message| Warning {
            file: art_label.clone(),
            line: 0,
            message,
        })
        .collect()
}

/// Build the final simulation tree once. The historical warning order is
/// the no-lookup build, then art lookup, then only new warnings from the
/// build with art. Synchronous conversion never looks up art, even when
/// a theater was specified for layer selection (design: perf #571).
fn attach_sim(
    import: &mut Import,
    options: &ImportOptions,
    art: &Document,
    notes: Option<Vec<Warning>>,
) {
    let inputs = sim::SimInputs {
        outcome: &import.outcome,
        art,
        arts: notes.as_ref().map(|_| &import.arts),
        quirks: &options.quirks,
        art_quirks: &options.art,
        ini_quirks: &options.ini,
        sim_quirks: &options.sim,
    };
    let (node, warnings, mut extra) = sim::build_for_import(inputs);
    sim::attach(&mut import.tree, node);
    import.warnings.extend(warnings);
    if let Some(notes) = notes {
        import.warnings.extend(notes);
    }
    if !extra.is_empty() {
        // The builder already deduplicated each group independently.
        let held: std::collections::BTreeSet<_> = import.warnings.iter().collect();
        extra.retain(|w| !held.contains(w));
        import.warnings.extend(extra);
    }
}

/// Exact SHP header+frame-table length when `prefix` starts with a valid
/// SHP-TS file header (`u16 0`, width, height, frame count).
fn shp_table_bytes(prefix: &[u8], file_len: u64) -> Option<u64> {
    if prefix.len() < glasnost_fmt::shp::HEADER_LEN || prefix[0] != 0 || prefix[1] != 0 {
        return None;
    }
    let count = u64::from(u16::from_le_bytes([prefix[6], prefix[7]]));
    let needed = (glasnost_fmt::shp::HEADER_LEN as u64)
        .saturating_add(count.saturating_mul(glasnost_fmt::shp::FRAME_HEADER_LEN as u64));
    (needed <= file_len).then_some(needed)
}

/// Parse only complete SHP frame tables. The ordinary parser still checks
/// every frame's compression exactly as it does for a full sprite.
fn sprite_facts(bytes: &[u8]) -> Option<(i32, i32)> {
    let shp = glasnost_fmt::shp::Shp::parse(bytes).ok()?;
    Some((i32::try_from(shp.frames.len()).ok()?, i32::from(shp.height)))
}

/// Read frame counts and canvas heights once per name (#572). A 1 KiB
/// archive probe covers 42 frames. Loose files cannot share a window,
/// so probe 4 KiB (170 frames) to avoid a second read more often. Shared
/// windows can include pixels, but only headers are parsed. Request missing
/// table bytes separately and retry a failed partial read with the whole file.
async fn load_sprite_facts(
    vfs: &Vfs,
    names: BTreeSet<Vec<u8>>,
) -> BTreeMap<Vec<u8>, Option<(i32, i32)>> {
    use glasnost_vfs::{MountError, Resolved, ResolvedRange};

    let probe_len = |file: &Resolved| match file {
        Resolved::Member(_) => 1024,
        Resolved::Loose { .. } => 4096,
    };
    // Reserve half the 4 MiB output budget for retained prefixes (counting
    // each overlapping entry separately), half for missing table bytes.
    // Even the largest table (u16 frame count) fits in one suffix batch.
    const HALF_BATCH_BYTES: u64 = 2 * 1024 * 1024;
    const MAX_PREFIX: u64 = 16 * 1024;
    const BATCH_COUNT: usize = (HALF_BATCH_BYTES / MAX_PREFIX) as usize;

    let mut out = BTreeMap::new();
    let mut requests = Vec::new();
    for name in names {
        if let Some(file) = vfs.resolve_bytes(&name) {
            requests.push((name, file));
        } else {
            out.insert(name, None);
        }
    }

    // Keep adjacent tables in the same batch even when their names are
    // far apart. Invalid locations still get their individual read errors.
    requests.sort_by_cached_key(|(_, file)| {
        vfs.locate_resolved(file)
            .map(|loc| (loc.source, loc.offset))
            .map_err(|_| ())
    });
    let mut remaining = requests.into_iter().peekable();
    while let Some((_, first)) = remaining.peek() {
        let probe = probe_len(first);
        let (names, files): (Vec<_>, Vec<_>) =
            std::iter::from_fn(|| remaining.next_if(|(_, file)| probe_len(file) == probe))
                .take(BATCH_COUNT)
                .unzip();
        let prefixes = vfs
            .read_resolved_prefixes_adaptive(&files, probe, |_, bytes, len| {
                shp_table_bytes(bytes, len).map(|n| n.min(MAX_PREFIX))
            })
            .await;
        let mut suffixes = Vec::new();
        let mut retry = Vec::new();
        for ((name, file), result) in names.into_iter().zip(files).zip(prefixes) {
            match result {
                Ok(prefix) => {
                    let offset = prefix.len() as u64;
                    if let Some(needed) = shp_table_bytes(&prefix, file.len())
                        && needed > offset
                    {
                        let range = ResolvedRange {
                            file,
                            offset,
                            len: needed - offset,
                        };
                        suffixes.push((name, prefix, range));
                    } else {
                        out.insert(name, sprite_facts(&prefix));
                    }
                }
                Err(MountError::Io(_)) if probe < file.len() => retry.push((name, file)),
                Err(_) => {
                    out.insert(name, None);
                }
            }
        }

        let mut suffixes = suffixes.into_iter().peekable();
        while suffixes.peek().is_some() {
            let mut budget = HALF_BATCH_BYTES;
            let mut parts = Vec::new();
            let mut ranges = Vec::new();
            while let Some((name, prefix, range)) =
                suffixes.next_if(|(_, _, r)| ranges.is_empty() || r.len <= budget)
            {
                budget = budget.saturating_sub(range.len);
                parts.push((name, prefix));
                ranges.push(range);
            }
            let tails = vfs.read_resolved_ranges(&ranges).await;
            for (((name, mut prefix), range), result) in parts.into_iter().zip(ranges).zip(tails) {
                match result {
                    Ok(tail) => {
                        prefix.extend_from_slice(&tail);
                        drop(tail);
                        out.insert(name, sprite_facts(&prefix));
                    }
                    Err(MountError::Io(_)) => retry.push((name, range.file)),
                    Err(_) => {
                        out.insert(name, None);
                    }
                }
            }
        }
        // A custom source can reject short reads yet serve the whole file.
        // Apply the same byte budget to both prefix and suffix failures.
        vfs.visit_resolved(retry, |name, result| {
            out.insert(name, result.ok().as_deref().and_then(sprite_facts));
        })
        .await;
    }
    out
}

/// The turret table of every vehicle type that has one with an entry set
/// (S-0105 claim 43, Import mapping; `quirks.turret_table_fixed_type_only`).
fn turret_tables(
    outcome: &Outcome,
    fixed_type_only: bool,
) -> std::collections::BTreeMap<usize, turrets::TurretTable> {
    outcome
        .registries
        .get(&kinds::Kind::Vehicles)
        .into_iter()
        .flatten()
        .enumerate()
        .map(|(i, t)| (i, turrets::table_for(t, fixed_type_only)))
        .filter(|(_, table)| *table != turrets::EMPTY)
        .collect()
}

fn empty_layer(role: Role, file: &str, quirks: IniQuirks) -> Layer {
    Layer {
        role,
        file: file.to_owned(),
        doc: Document::empty(quirks),
    }
}

/// The synchronous part of [`import`]: layers, tree and coverage from
/// files already read.
pub fn convert(inputs: &Inputs, options: &ImportOptions) -> Import {
    let map = inputs.map.as_ref().map(|f| Parsed::new(f, options.ini));
    let art = inputs.art.clone().map(|f| Parsed::new(f, options.ini));
    let Prepared {
        mut import, art, ..
    } = prepare(inputs, options, map, art);
    attach_sim(&mut import, options, &art, None);
    import
}

struct Prepared {
    import: Import,
    map: Document,
    art: Arc<Document>,
}

/// Layer the inputs and emit the common tree before art lookup and sim.
fn prepare(
    inputs: &Inputs,
    options: &ImportOptions,
    map: Option<Parsed<&InputFile>>,
    art: Option<Parsed<InputFile>>,
) -> Prepared {
    let q = options.ini;
    let mut ini_warnings = Vec::new();
    let mut errors = Vec::new();
    let mut warnings = inputs.mode_warnings.clone();
    let mut record = emit::ImportRecord {
        game: match options.game {
            GameKind::Skirmish => "skirmish".into(),
            GameKind::Campaign => "campaign".into(),
        },
        theater: options.theater.map(|t| t.identifier().to_owned()),
        ..Default::default()
    };
    let mut note_input = |role: &str, f: &InputFile| {
        record.inputs.push((
            role.to_owned(),
            f.name.clone(),
            f.origin.clone(),
            f.sha256(),
        ));
    };

    let mut layers = Vec::new();
    let mut bad_language_rules = false;
    // spec: S-0006 claim 1 (the base rules first)
    match &inputs.base {
        Some(f) => {
            note_input("base rules", f);
            layers.push(Layer {
                role: Role::Base,
                file: f.label(),
                doc: inputs::parse(f, q, &mut ini_warnings),
            });
        }
        None => {
            // spec: S-0005 claim 16 (a missing base rules file is treated as empty)
            warnings.push(Warning {
                file: inputs::BASE_RULES.into(),
                line: 0,
                message: "the base rules file cannot be resolved; it is treated as empty (S-0005 claim 16)".into(),
            });
            layers.push(empty_layer(Role::Base, inputs::BASE_RULES, q));
        }
    }
    // spec: S-0006 claims 1 and 12 (the language rules file, only with a valid digest)
    if let Some(f) = &inputs.language {
        let doc = inputs::parse(f, q, &mut ini_warnings);
        match inputs::check_digest(&doc) {
            DigestCheck::Valid | DigestCheck::Empty => {
                note_input("language rules", f);
                layers.push(Layer {
                    role: Role::Language,
                    file: f.label(),
                    doc,
                });
            }
            bad => {
                // spec: S-0006 claim 12 (program start: a departure, our engine starts without the file)
                bad_language_rules = true;
                warnings.push(Warning {
                    file: f.label(),
                    line: 0,
                    message: format!(
                        "the language rules file's integrity digest is {}; the original refuses to start, \
                         this import ignores the file (S-0006 claim 12, a departure)",
                        if bad == DigestCheck::Missing { "missing" } else { "wrong" }
                    ),
                });
            }
        }
    }
    // spec: S-0006 claim 12 (game start: a failing language rules file skips the whole game-mode layer)
    let skip_mode = bad_language_rules && options.quirks.bad_language_rules_skips_mode;
    if skip_mode && options.game == GameKind::Skirmish {
        warnings.push(Warning {
            file: inputs::LANGUAGE_RULES.into(),
            line: 0,
            message: "because the language rules file fails its check, the game-mode layer is skipped and \
                      the colour-adjustment table takes only the map's entries (S-0006 claim 12)"
                .into(),
        });
    }
    // spec: S-0006 claim 1 (the game-mode layer in every skirmish or multiplayer game, empty if it has no file)
    if options.game == GameKind::Skirmish && !skip_mode {
        match &inputs.mode {
            Some(f) => {
                note_input("game mode", f);
                layers.push(Layer {
                    role: Role::Mode,
                    file: f.label(),
                    doc: inputs::parse(f, q, &mut ini_warnings),
                });
            }
            None => {
                if let Some(name) = &inputs.mode_name {
                    warnings.push(Warning {
                        file: name.clone(),
                        line: 0,
                        message: "the game-mode file cannot be resolved; the mode layer is empty (S-0005 claim 19)".into(),
                    });
                }
                layers.push(empty_layer(Role::Mode, "(no game-mode file)", q));
            }
        }
    }
    // spec: S-0006 claim 1 (the map layer last)
    match map {
        Some(map) => {
            note_input("map", map.file);
            ini_warnings.extend(map.warnings);
            layers.push(Layer {
                role: Role::Map,
                file: map.file.label(),
                doc: map.doc,
            });
        }
        None => layers.push(empty_layer(Role::Map, "(no map)", q)),
    }

    let (art, art_label, art_file) = match art {
        Some(art) => {
            note_input("art database", &art.file);
            ini_warnings.extend(art.warnings);
            (art.doc, art.file.label(), Some(art.file))
        }
        None => (Document::empty(q), inputs::ART.to_owned(), None),
    };
    for (a, b) in &inputs.case_clashes {
        // spec: S-0005 Edge cases (an error at import until one of the two is removed)
        errors.push(format!(
            "the game directory holds {a} and {b}, whose names differ only in letter case; remove one \
             (S-0005 Edge cases)"
        ));
    }
    for name in &inputs.missing_databases {
        // spec: S-0005 claim 16 (required databases)
        errors.push(format!(
            "{name} cannot be resolved or holds no section: the original refuses to start (S-0005 claim 16)"
        ));
    }
    for name in &inputs.shadowing_loose {
        warnings.push(Warning {
            file: name.clone(),
            line: 0,
            message:
                "a loose file of this name would override the archive copy; it is not used because \
                      the mod layer is off (S-0005 claim 1, PLAN.md 4.3)"
                    .into(),
        });
    }

    for (k, v) in q_named(&options.ini) {
        record.quirks.push((k.to_owned(), v));
    }
    for (k, v) in options.quirks.named() {
        record.quirks.push((k.to_owned(), v));
    }
    for (k, v) in options.art.named() {
        record.quirks.push((k.to_owned(), v));
    }
    for (k, v) in options.sim.named() {
        record.quirks.push((k.to_owned(), v));
    }

    // spec: S-0001 Edge cases (warning: a key that differs from a read key only in letter case)
    for l in &layers {
        warnings.extend(coverage::case_warnings(&l.doc, &l.file));
    }
    warnings.extend(coverage::case_warnings(&art, &art_label));
    // spec: S-0004 claim 14 (the snow suffix selects the art section of building and aircraft references)
    let select = layers::ArtSelect {
        snow: options.theater == Some(Theater::Snow),
        quirks: options.art,
    };
    let outcome = layers::apply_in(
        &layers,
        &art,
        &art_label,
        options.game,
        &options.quirks,
        bad_language_rules,
        &select,
    );
    warnings.extend(ini_warnings.into_iter().map(|(file, w)| {
        Warning {
            file,
            line: w.line,
            message: w
                .to_string()
                .split_once(": ")
                .map_or_else(|| w.to_string(), |(_, m)| m.to_owned()),
        }
    }));
    warnings.extend(outcome.warnings.iter().cloned());

    let (tree, provenance) = emit::emit_with(&outcome, &record, &art, options.diagnostics);
    let turret_tables = turret_tables(&outcome, options.sim.turret_table_fixed_type_only);
    let base_doc = layers.first().map(|l| &l.doc);
    let coverage = if options.diagnostics {
        base_doc
            .map(|b| coverage::rows(b, &art, &outcome))
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    let art = Arc::new(art);
    let art_doc = ArtDocCache::new(art_file.as_ref().filter(|_| q == IniQuirks::default()).map(
        |f| CachedArtDoc {
            doc: Arc::clone(&art),
            bytes: Arc::from(f.bytes.as_slice()),
        },
    ));
    let import = Import {
        outcome,
        tree,
        provenance,
        coverage,
        errors,
        warnings,
        arts: Default::default(),
        art_sources: Default::default(),
        legacy_sources: Default::default(),
        resource_runs: None,
        overlay_types: Vec::new(),
        art_file,
        art_doc,
        turret_tables,
    };
    let map = layers.pop().expect("the map layer is always last").doc;
    Prepared { import, map, art }
}

fn q_named(q: &IniQuirks) -> [(&'static str, bool); 7] {
    [
        (
            "ini_final_line_needs_newline",
            q.ini_final_line_needs_newline,
        ),
        ("ini_trim_defect", q.ini_trim_defect),
        ("ini_duplicate_hash_order", q.ini_duplicate_hash_order),
        ("ini_hash_identity", q.ini_hash_identity),
        ("percent_list_integer_prefix", q.percent_list_integer_prefix),
        ("list_items_untrimmed", q.list_items_untrimmed),
        ("decimal_conversion_rounding", q.decimal_conversion_rounding),
    ]
}
