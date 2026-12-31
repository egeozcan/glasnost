//! Optional local presentation data. Only the renderer and HUD see this
//! layer. The import, rules hashes and serializable game state never do.

mod composite;
mod mesh;
mod raster;
mod resources;
mod sheet;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;

use std::collections::BTreeMap;
use std::sync::Arc;

use glasnost_convert::Import;
use glasnost_convert::kinds::Kind as ArtKind;
use glasnost_sim::econ::TypeRef;
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_ui::hud::CAMEO;
use glasnost_vfs::Vfs;
use image::RgbaImage;
use serde::Deserialize;

use crate::mapview::build::{Assets, find_type, rule_bool};
pub(crate) use composite::{Composite, Composites};
pub(crate) use raster::Poses;
pub use resources::Bundle;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use resources::resource_name;
pub(crate) use resources::{MANIFEST, valid_name};
use resources::{Resources, Result};
pub(crate) use sheet::{EffectGrid, Frames, Sheet};

pub(crate) const DIRECTORY: &str = "glasnost-art";
const MAX_ENTRIES: usize = 256;
const MAX_WARNINGS: usize = 24;

#[derive(Default, Debug, Clone)]
pub(crate) struct Pack {
    pub(crate) sprites: BTreeMap<Vec<u8>, Sheet>,
    pub(crate) icons: BTreeMap<TypeRef, Arc<RgbaImage>>,
    pub(crate) models: BTreeMap<(ArtKind, usize), Model>,
}

#[derive(Debug, Clone)]
pub(crate) struct Model {
    id: usize,
    mesh: Arc<mesh::Mesh>,
    pub(crate) size: u32,
    yaw: f32,
    pub(crate) shadow: bool,
    pub(crate) ground_anchor: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    // Deserialize the entries independently. A schema error should cost
    // us just that one replacement.
    entries: Vec<Box<serde_json::value::RawValue>>,
}

#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum Entry {
    Model {
        model: String,
        kind: Option<String>,
        file: String,
        size: Option<u32>,
        #[serde(default)]
        yaw: f32,
    },
    Sprite(sheet::Grid),
    Icon {
        icon: String,
        kind: Option<String>,
        file: String,
    },
}

impl Entry {
    /// Validate a package declaration without making assumptions about
    /// which type IDs or sprites the player's chosen map will resolve.
    fn primary_file(&self) -> Result<&str> {
        let (target, file) = match self {
            Self::Model {
                model,
                file,
                size,
                yaw,
                kind,
            } => {
                mesh::model_extension(file)?;
                model_size(*size, *yaw)?;
                if let Some(k) = kind {
                    named_kind(MODEL_KINDS, k)?;
                }
                (model, file)
            }
            Self::Icon { icon, file, kind } => {
                resources::image_format(file)?;
                if let Some(k) = kind {
                    named_kind(ICON_KINDS, k)?;
                }
                (icon, file)
            }
            Self::Sprite(grid) => {
                resources::image_format(&grid.file)?;
                grid.dimensions()?;
                (&grid.sprite, &grid.file)
            }
        };
        if target.trim().is_empty() || target.chars().any(char::is_control) {
            return Err("invalid art target");
        }
        if !valid_name(file) {
            return Err("invalid file name");
        }
        Ok(file)
    }

    fn label(&self) -> String {
        let (kind, target, file) = match self {
            Self::Icon { icon, file, .. } => ("icon", icon, file),
            Self::Sprite(grid) => ("sprite", &grid.sprite, &grid.file),
            Self::Model { model, file, .. } => ("model", model, file),
        };
        // Don't echo arbitrary paths or malformed input to the log.
        let target = if valid_name(target) { target } else { "?" };
        let file = if valid_name(file) {
            file
        } else {
            "invalid file name"
        };
        // Leave room for both labels beside the reason on a small menu.
        fn short(s: &str) -> String {
            match s.get(..36) {
                Some(prefix) if prefix != s => format!("{prefix}..."),
                _ => s.into(),
            }
        }
        format!("{kind} {}, {}", short(target), short(file))
    }
}

const MODEL_KINDS: &[(&str, ArtKind)] = &[
    ("vehicle", ArtKind::Vehicles),
    ("aircraft", ArtKind::Aircraft),
];
const ICON_KINDS: &[(&str, Kind)] = &[
    ("building", Kind::Building),
    ("vehicle", Kind::Vehicle),
    ("infantry", Kind::Infantry),
    ("aircraft", Kind::Aircraft),
];

fn model_size(size: Option<u32>, yaw: f32) -> Result<u32> {
    let size = size.unwrap_or(64);
    if !(4..=128).contains(&size) || !yaw.is_finite() || yaw.abs() > 360.0 {
        return Err("model size or yaw out of range");
    }
    Ok(size)
}

fn named_kind<K: Copy>(kinds: &[(&str, K)], requested: &str) -> Result<K> {
    kinds
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(requested))
        .map(|&(_, kind)| kind)
        .ok_or("unsupported kind for this target")
}

// Different type registries may use the same name (S-0007 A22(e)).
// Never infer the kind from iteration order.
fn resolve_type<K: Copy, T>(
    kinds: &[(&str, K)],
    requested: Option<&str>,
    lookup: impl Fn(K) -> Option<T>,
    unknown: &'static str,
) -> Result<T> {
    if let Some(requested) = requested {
        let kind = named_kind(kinds, requested)?;
        return lookup(kind).ok_or("unknown type ID for requested kind");
    }
    let mut matches = kinds.iter().filter_map(|&(_, kind)| lookup(kind));
    let target = matches.next().ok_or(unknown)?;
    if matches.next().is_some() {
        return Err("ambiguous type ID, specify kind");
    }
    Ok(target)
}

fn icon_type(rules: &SimRules, name: &str, requested: Option<&str>) -> Result<TypeRef> {
    let folded = name.as_bytes().to_ascii_lowercase();
    resolve_type(
        ICON_KINDS,
        requested,
        |kind| {
            rules
                .index_of_folded(kind, &folded)
                .map(|index| TypeRef { kind, index })
        },
        "unknown icon type",
    )
}

/// Fit to a card, retaining aspect ratio. Filter premultiplied channels so
/// transparent padding doesn't tint the visible edges.
pub(crate) fn fit_icon(image: &Arc<RgbaImage>, bounds: (i32, i32)) -> Arc<RgbaImage> {
    let (w, h) = image.dimensions();
    let scale = (bounds.0 as f32 / w as f32).min(bounds.1 as f32 / h as f32);
    let fitted = |n: u32| ((n as f32 * scale).round() as u32).max(1);
    if (fitted(w), fitted(h)) == (w, h) {
        return image.clone();
    }
    let mut tmp = (**image).clone();
    for pixel in tmp.pixels_mut() {
        let a = u32::from(pixel[3]);
        for c in &mut pixel.0[..3] {
            *c = ((u32::from(*c) * a + 127) / 255) as u8;
        }
    }
    let mut resized = image::imageops::thumbnail(&tmp, fitted(w), fitted(h));
    for pixel in resized.pixels_mut() {
        let a = u32::from(pixel[3]);
        for c in &mut pixel.0[..3] {
            *c = ((u32::from(*c) * 255 + a / 2) / a.max(1)).min(255) as u8;
        }
    }
    Arc::new(resized)
}

struct Loader<'a> {
    files: Resources<'a>,
    import: &'a Import,
    assets: &'a Assets,
    rules: Option<&'a SimRules>,
    fitted: BTreeMap<String, Arc<RgbaImage>>,
    meshes: BTreeMap<String, Result<Arc<mesh::Mesh>>>,
    model_pixels: u64,
    sheet_pixels: u64,
    pack: Pack,
}

impl Loader<'_> {
    fn sprite_frames(&self, key: &[u8]) -> Result<Option<usize>> {
        // spec: S-0007 claims 6, 11, 13 and 15, S-0402 claim 5a. A file
        // extension alone can't distinguish map colour frames from tiles,
        // fog or light masks. Harvesting uses a fixed name outside the import.
        if key != crate::mapview::harvesting::SPRITE_FILE
            && !self.import.arts.values().any(|a| {
                a.sprite
                    .iter()
                    .chain(a.building_sprites.values())
                    .any(|name| name.eq_ignore_ascii_case(key))
            })
        {
            return Err("target is not a resolved colour sprite");
        }
        // The import resolves all types, but a map only loads the terrain,
        // overlays and smudges it uses. Ignore inactive mappings without
        // opening files or spending any of the pack's budgets.
        let Some(bytes) = self.assets.get(key) else {
            return Ok(None);
        };
        glasnost_fmt::shp::Shp::parse(bytes)
            .map(|shp| Some(shp.frames.len()))
            .map_err(|_| "invalid sprite target")
    }

    async fn install(&mut self, id: usize, entry: Entry) -> Result<()> {
        match entry {
            Entry::Model {
                model,
                kind,
                file,
                size,
                yaw,
            } => {
                let (kind, idx) = resolve_type(
                    MODEL_KINDS,
                    kind.as_deref(),
                    |k| find_type(self.import, k, model.as_bytes()).map(|i| (k, i)),
                    "unknown vehicle or aircraft type",
                )?;
                if self.pack.models.contains_key(&(kind, idx)) {
                    return Err("duplicate model");
                }
                let size = model_size(size, yaw)?;
                // Reserve the worst-case cropped rectangles of all headings
                // at load time. Turning a unit can never evict another model.
                let cost = 32 * u64::from(size + 2).pow(2);
                if cost > self.model_pixels {
                    return Err("model pixel limit exceeded");
                }
                let key = file.to_ascii_lowercase();
                let mesh = if let Some(result) = self.meshes.get(&key) {
                    result.clone()?
                } else {
                    let result = mesh::load(&mut self.files, &file).await;
                    self.meshes.insert(key, result.clone());
                    result?
                };
                self.model_pixels -= cost;
                // spec: S-0105 claims 29, 40 and 44 (no-shadow and ground anchors).
                let shadow = !rule_bool(self.import, kind, idx, b"NoShadow", false);
                let ground_anchor = kind == ArtKind::Aircraft
                    || rule_bool(self.import, kind, idx, b"HunterSeeker", false);
                self.pack.models.insert(
                    (kind, idx),
                    Model {
                        id,
                        mesh,
                        size,
                        yaw,
                        shadow,
                        ground_anchor,
                    },
                );
            }
            Entry::Sprite(grid) => {
                let key = grid.sprite.as_bytes().to_ascii_uppercase();
                if self.pack.sprites.contains_key(&key) {
                    return Err("duplicate sprite");
                }
                let Some(count) = self.sprite_frames(&key)? else {
                    return Ok(());
                };
                let img = self.files.image(&grid.file).await?;
                let sheet = Sheet::new(id, img, count, grid, &mut self.sheet_pixels)?;
                self.pack.sprites.insert(key, sheet);
            }
            Entry::Icon { icon, kind, file } => {
                let rules = self.rules.ok_or("unknown icon type")?;
                let ty = icon_type(rules, &icon, kind.as_deref())?;
                if self.pack.icons.contains_key(&ty) {
                    return Err("duplicate icon");
                }
                if self.pack.icons.len() >= 128 {
                    return Err("icon limit exceeded");
                }
                let image = self.files.image(&file).await?;
                let fitted = self
                    .fitted
                    .entry(file.to_ascii_lowercase())
                    .or_insert_with(|| fit_icon(&image, CAMEO));
                self.pack.icons.insert(ty, fitted.clone());
            }
        }
        Ok(())
    }
}

fn manifest(bytes: &[u8]) -> Result<Manifest> {
    let m: Manifest = serde_json::from_slice(bytes).map_err(|_| "invalid manifest")?;
    if m.version != 1 {
        return Err("unsupported pack version");
    }
    if m.entries.len() > MAX_ENTRIES {
        return Err("too many entries");
    }
    Ok(m)
}

/// Parse the same declarations for archive imports and directory staging.
fn package_entries(bytes: &[u8]) -> std::result::Result<Vec<Entry>, String> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("pack.json: expected a JSON object".into());
    }
    let manifest = manifest(bytes).map_err(|why| format!("pack.json: {why}"))?;
    if manifest.entries.is_empty() {
        return Err("pack.json needs at least one entry".into());
    }
    manifest
        .entries
        .iter()
        .enumerate()
        .map(|(i, raw)| {
            if !raw.get().starts_with('{') {
                return Err(format!("pack.json: expected an object at entry {}", i + 1));
            }
            serde_json::from_str(raw.get())
                .map_err(|_| format!("pack.json: invalid art entry {}", i + 1))
        })
        .collect()
}

fn primary_file(entry: &Entry, index: usize) -> std::result::Result<&str, String> {
    entry
        .primary_file()
        .map_err(|why| format!("pack.json entry {}: {why}", index + 1))
}

impl Bundle {
    /// Validate declarations before enabling a mod. Type lookup and decoding
    /// still happen per entry, against the final rules of the selected map.
    pub(crate) fn check(&self) -> std::result::Result<(), String> {
        let bytes = self.get(MANIFEST).ok_or("Missing glasnost-art/pack.json")?;
        for (i, entry) in package_entries(bytes)?.iter().enumerate() {
            let file = primary_file(entry, i)?;
            if self.get(file).is_none() {
                return Err(format!("Missing art file: {file}"));
            }
        }
        Ok(())
    }
}

/// Decode each primary once without requiring an installation. The same
/// reader stages just the files the game requests, with no directory glob.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) async fn stage_files(
    read: &mut impl FnMut(&str, u64) -> Result<Vec<u8>>,
) -> std::result::Result<(), String> {
    let mut files = Resources::staging(read);
    let bytes = files.read(MANIFEST).await?;
    let mut models = std::collections::BTreeSet::new();
    for (i, entry) in package_entries(&bytes)?.iter().enumerate() {
        let name = primary_file(entry, i)?;
        let error = |why: &'static str| format!("{DIRECTORY}/{name} (entry {}): {why}", i + 1);
        match entry {
            Entry::Model { .. } => {
                if models.insert(name.to_ascii_lowercase()) {
                    mesh::load(&mut files, name).await.map_err(error)?;
                }
            }
            Entry::Icon { .. } | Entry::Sprite(_) => {
                // Images are cached, but each grid must fit the shared pixels.
                let image = files.image(name).await.map_err(error)?;
                if let Entry::Sprite(grid) = entry {
                    grid.cell_size(&image).map_err(error)?;
                }
            }
        }
    }
    Ok(())
}

pub(crate) async fn load(
    vfs: &Vfs,
    bundle: Option<&Bundle>,
    import: &Import,
    assets: &Assets,
    rules: Option<&SimRules>,
    warnings: &mut Vec<String>,
) -> Pack {
    let mut files = match bundle {
        Some(b) => Resources::bundled(b),
        None => match Resources::picked(vfs) {
            Some(picked) => picked,
            None => return Pack::default(),
        },
    };
    let mut warn = |message: String| {
        if bundle.is_none() {
            log::warn!("{message}");
        }
        warnings.push(message);
    };
    let manifest = match files.read(MANIFEST).await.and_then(|b| manifest(&b)) {
        Ok(m) => m,
        Err(e) => {
            warn(format!(
                "{DIRECTORY}/{MANIFEST} ignored ({e}), using original art"
            ));
            return Pack::default();
        }
    };
    let mut loader = Loader {
        files,
        import,
        assets,
        rules,
        fitted: BTreeMap::new(),
        meshes: BTreeMap::new(),
        model_pixels: 8 * 1024 * 1024,
        sheet_pixels: 4 * 1024 * 1024,
        pack: Pack::default(),
    };
    let mut bad = 0;
    for (i, value) in manifest.entries.into_iter().enumerate() {
        let (label, result) = match serde_json::from_str::<Entry>(value.get()) {
            Ok(entry) => (entry.label(), loader.install(i, entry).await),
            Err(_) => ("unknown target".into(), Err("invalid entry fields")),
        };
        if let Err(e) = result {
            bad += 1;
            if bad <= MAX_WARNINGS {
                warn(format!(
                    "{DIRECTORY} entry {} skipped ({e}), keeping existing art ({label})",
                    i + 1
                ));
            }
        }
    }
    if bad > MAX_WARNINGS {
        warn(format!(
            "{DIRECTORY} skipped {} more invalid entries",
            bad - MAX_WARNINGS
        ));
    }
    loader.pack
}
