//! Optional local presentation data. Only the renderer and HUD see this
//! layer. The import, rules hashes and serializable game state never do.

mod composite;
mod mesh;
mod raster;
mod resources;
mod sheet;
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) mod tests;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glam::Vec3;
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
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use resources::resource_name;
pub use resources::{ArtLayers, Bundle};
pub(crate) use resources::{MANIFEST, valid_name};
use resources::{Resources, Result};
pub(crate) use sheet::{EffectGrid, Frames, Sheet};

pub(crate) const DIRECTORY: &str = "glasnost-art";
const MAX_ENTRIES: usize = 256;
const MAX_WARNINGS: usize = 24;

/// Whether a map warning or live note originated from `glasnost-art` (with or
/// without a multi-layer mod-name prefix).
pub(crate) fn is_warning(message: &str) -> bool {
    message.starts_with(DIRECTORY)
        || message
            .split_once(": ")
            .is_some_and(|(_, rest)| rest.starts_with(DIRECTORY))
}

#[derive(Default, Debug, Clone)]
pub(crate) struct Pack {
    pub(crate) sprites: BTreeMap<Vec<u8>, Sheet>,
    pub(crate) icons: BTreeMap<TypeRef, Arc<RgbaImage>>,
    /// Opt-in `version: 2` HD icons (`scale > 1`), kept alongside the 1× base
    /// cameo in `icons` so logical layout and v1 packs stay untouched.
    pub(crate) hd_icons: BTreeMap<TypeRef, (Arc<RgbaImage>, u8)>,
    pub(crate) models: BTreeMap<(ArtKind, usize), Model>,
}

impl Pack {
    /// Whether this pack contains any HD map artwork (`scale > 1` sprites or
    /// models). Icon-only packs return `false` so map rendering stays at 1×.
    pub(crate) fn has_hd_map_art(&self) -> bool {
        self.sprites.values().any(Sheet::is_hd) || self.models.values().any(|m| m.max_scale > 1)
    }
}

#[derive(Debug, Clone)]
pub(crate) struct Model {
    id: usize,
    /// Optional layer name for multi-layer runtime diagnostics (`None` for single/loose pack).
    layer: Option<Arc<str>>,
    /// 1-based entry index within this layer's `pack.json` for diagnostics.
    entry: usize,
    mesh: Arc<mesh::Mesh>,
    turret: Option<Arc<mesh::Mesh>>,
    barrel: Option<Arc<mesh::Mesh>>,
    turret_offset: [f32; 3],
    barrel_offset: [f32; 3],
    pub(crate) size: u32,
    yaw: f32,
    pub(crate) shadow: bool,
    pub(crate) ground_anchor: bool,
    /// Maximum HD rasterization density (`1` for v1 / default, `2..=4` for v2 opt-in).
    pub(crate) max_scale: u8,
}

impl Model {
    pub(crate) fn is_articulated(&self) -> bool {
        self.turret.is_some() || self.barrel.is_some()
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    // Deserialize the entries independently. A schema error should cost
    // us just that one replacement.
    entries: Vec<Box<serde_json::value::RawValue>>,
}

// Optional fields can be omitted. An explicit null is never valid.
fn present<'de, T: Deserialize<'de>, D: serde::Deserializer<'de>>(
    d: D,
) -> std::result::Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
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
        #[serde(default, deserialize_with = "present")]
        scale: Option<u8>,
        #[serde(default, deserialize_with = "present")]
        turret_file: Option<String>,
        #[serde(default, deserialize_with = "present")]
        barrel_file: Option<String>,
        #[serde(default, deserialize_with = "present")]
        turret_offset: Option<[f32; 3]>,
        #[serde(default, deserialize_with = "present")]
        barrel_offset: Option<[f32; 3]>,
    },
    Sprite(sheet::Grid),
    Icon {
        icon: String,
        kind: Option<String>,
        file: String,
        #[serde(default, deserialize_with = "present")]
        scale: Option<u8>,
    },
}

fn entry_scale(version: u32, scale: Option<u8>) -> Result<u8> {
    match (version, scale) {
        (1, Some(_)) => Err("scale requires pack version 2"),
        (_, None) => Ok(1),
        (_, Some(s)) if (1..=4).contains(&s) => Ok(s),
        _ => Err("scale must be between 1 and 4"),
    }
}

fn validate_offset(offset: Option<[f32; 3]>) -> Result<[f32; 3]> {
    let o = offset.unwrap_or([0.0, 0.0, 0.0]);
    if o.iter().any(|v| !v.is_finite() || v.abs() > 1000.0) {
        return Err("model offset out of range");
    }
    Ok(o)
}

impl Entry {
    /// Validate a package declaration without making assumptions about
    /// which type IDs or sprites the player's chosen map will resolve,
    /// returning all referenced files in declaration order.
    fn declared_files(&self, version: u32) -> Result<Vec<&str>> {
        let mut files = Vec::with_capacity(3);
        let target = match self {
            Self::Model {
                model,
                file,
                size,
                yaw,
                kind,
                scale,
                turret_file,
                barrel_file,
                turret_offset,
                barrel_offset,
            } => {
                mesh::model_extension(file)?;
                model_size(*size, *yaw)?;
                entry_scale(version, *scale)?;
                validate_offset(*turret_offset)?;
                validate_offset(*barrel_offset)?;
                if let Some(k) = kind {
                    named_kind(MODEL_KINDS, k)?;
                }
                files.push(file.as_str());
                if let Some(tf) = turret_file {
                    mesh::model_extension(tf)?;
                    files.push(tf.as_str());
                }
                if let Some(bf) = barrel_file {
                    mesh::model_extension(bf)?;
                    files.push(bf.as_str());
                }
                model
            }
            Self::Icon {
                icon,
                file,
                kind,
                scale,
            } => {
                resources::image_format(file)?;
                entry_scale(version, *scale)?;
                if let Some(k) = kind {
                    named_kind(ICON_KINDS, k)?;
                }
                files.push(file.as_str());
                icon
            }
            Self::Sprite(grid) => {
                resources::image_format(&grid.file)?;
                grid.dimensions(version)?;
                files.push(grid.file.as_str());
                &grid.sprite
            }
        };
        if target.trim().is_empty() || target.chars().any(char::is_control) {
            return Err("invalid art target");
        }
        for file in &files {
            if !valid_name(file) {
                return Err("invalid file name");
            }
        }
        Ok(files)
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

struct LayerLoader<'a, 'b> {
    files: Resources<'a>,
    layer: Option<Arc<str>>,
    version: u32,
    import: &'a Import,
    assets: &'a Assets,
    rules: Option<&'a SimRules>,
    /// Per-layer derivative cache keyed by `(folded_filename, target_scale)` so
    /// 1× and HD variants of the same image never alias, and layers stay isolated.
    fitted: BTreeMap<(String, u8), Arc<RgbaImage>>,
    raw_meshes: BTreeMap<String, Result<Arc<mesh::RawMesh>>>,
    meshes: BTreeMap<String, Result<Arc<mesh::Mesh>>>,
    seen_models: BTreeSet<(ArtKind, usize)>,
    seen_sprites: BTreeSet<Vec<u8>>,
    seen_icons: BTreeSet<TypeRef>,
    model_pixels: &'b mut u64,
    sheet_pixels: &'b mut u64,
    pack: &'b mut Pack,
}

impl LayerLoader<'_, '_> {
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

    async fn load_raw_mesh(&mut self, file: &str) -> Result<Arc<mesh::RawMesh>> {
        let key = file.to_ascii_lowercase();
        if let Some(result) = self.raw_meshes.get(&key) {
            return result.clone();
        }
        let result = mesh::load_raw(&mut self.files, file).await;
        self.raw_meshes.insert(key, result.clone());
        result
    }

    async fn load_static_mesh(&mut self, file: &str) -> Result<Arc<mesh::Mesh>> {
        let key = file.to_ascii_lowercase();
        if let Some(result) = self.meshes.get(&key) {
            return result.clone();
        }
        let result = match self.load_raw_mesh(file).await {
            Ok(raw) => {
                let centre = raw.min + (raw.max - raw.min) * Vec3::new(0.5, 0.0, 0.5);
                raw.normalize_body(centre, 1.0 / raw.span)
            }
            Err(e) => Err(e),
        };
        self.meshes.insert(key, result.clone());
        result
    }

    async fn install(&mut self, id: usize, entry_num: usize, entry: Entry) -> Result<()> {
        match entry {
            Entry::Model {
                model,
                kind,
                file,
                size,
                yaw,
                scale,
                turret_file,
                barrel_file,
                turret_offset,
                barrel_offset,
            } => {
                let max_scale = entry_scale(self.version, scale)?;
                let turret_offset = validate_offset(turret_offset)?;
                let barrel_offset = validate_offset(barrel_offset)?;
                let (kind, idx) = resolve_type(
                    MODEL_KINDS,
                    kind.as_deref(),
                    |k| find_type(self.import, k, model.as_bytes()).map(|i| (k, i)),
                    "unknown vehicle or aircraft type",
                )?;
                if self.seen_models.contains(&(kind, idx)) {
                    return Err("duplicate model");
                }
                let size = model_size(size, yaw)?;
                // Reserve the worst-case 1× cropped rectangles of all 32 headings
                // at load time. Turning a unit can never evict another model; HD
                // and articulated poses use separate bounded transient caches.
                let cost = 32 * u64::from(size + 2).pow(2);
                if cost > *self.model_pixels {
                    return Err("model pixel limit exceeded");
                }
                let (mesh, turret, barrel, norm_turret_offset, norm_barrel_offset) =
                    if turret_file.is_none() && barrel_file.is_none() {
                        let mesh = self.load_static_mesh(&file).await?;
                        (mesh, None, None, [0.0; 3], [0.0; 3])
                    } else {
                        let body_raw = self.load_raw_mesh(&file).await?;
                        let turret_raw = match turret_file.as_deref() {
                            Some(tf) => Some(self.load_raw_mesh(tf).await?),
                            None => None,
                        };
                        let barrel_raw = match barrel_file.as_deref() {
                            Some(bf) => Some(self.load_raw_mesh(bf).await?),
                            None => None,
                        };
                        let centre =
                            body_raw.min + (body_raw.max - body_raw.min) * Vec3::new(0.5, 0.0, 0.5);
                        let t_off = Vec3::from(turret_offset);
                        let b_off = Vec3::from(barrel_offset);
                        let mut norm_span = body_raw.span;
                        if let Some(t) = &turret_raw {
                            norm_span = norm_span.max(t_off.length() + t.max_radius);
                        }
                        if let Some(b) = &barrel_raw {
                            norm_span =
                                norm_span.max(t_off.length() + b_off.length() + b.max_radius);
                        }
                        if !norm_span.is_finite() || norm_span <= 0.0 {
                            return Err("empty geometry");
                        }
                        let inv_span = 1.0 / norm_span;
                        let body_mesh = body_raw.normalize_body(centre, inv_span)?;
                        let turret_mesh = turret_raw
                            .as_ref()
                            .map(|t| t.scale_part(inv_span))
                            .transpose()?;
                        let barrel_mesh = barrel_raw
                            .as_ref()
                            .map(|b| b.scale_part(inv_span))
                            .transpose()?;
                        (
                            body_mesh,
                            turret_mesh,
                            barrel_mesh,
                            (t_off * inv_span).to_array(),
                            (b_off * inv_span).to_array(),
                        )
                    };
                *self.model_pixels -= cost;
                // spec: S-0105 claims 29, 40 and 44 (no-shadow and ground anchors).
                let shadow = !rule_bool(self.import, kind, idx, b"NoShadow", false);
                let ground_anchor = kind == ArtKind::Aircraft
                    || rule_bool(self.import, kind, idx, b"HunterSeeker", false);
                self.seen_models.insert((kind, idx));
                self.pack.models.insert(
                    (kind, idx),
                    Model {
                        id,
                        layer: self.layer.clone(),
                        entry: entry_num,
                        mesh,
                        turret,
                        barrel,
                        turret_offset: norm_turret_offset,
                        barrel_offset: norm_barrel_offset,
                        size,
                        yaw,
                        shadow,
                        ground_anchor,
                        max_scale,
                    },
                );
            }
            Entry::Sprite(grid) => {
                grid.dimensions(self.version)?;
                let key = grid.sprite.as_bytes().to_ascii_uppercase();
                if self.seen_sprites.contains(&key) {
                    return Err("duplicate sprite");
                }
                let Some(count) = self.sprite_frames(&key)? else {
                    return Ok(());
                };
                let img = self.files.image(&grid.file).await?;
                let sheet = Sheet::new(
                    id,
                    self.layer.clone(),
                    entry_num,
                    img,
                    count,
                    grid,
                    self.version,
                    self.sheet_pixels,
                )?;
                self.seen_sprites.insert(key.clone());
                self.pack.sprites.insert(key, sheet);
            }
            Entry::Icon {
                icon,
                kind,
                file,
                scale,
            } => {
                let scale = entry_scale(self.version, scale)?;
                let rules = self.rules.ok_or("unknown icon type")?;
                let ty = icon_type(rules, &icon, kind.as_deref())?;
                if self.seen_icons.contains(&ty) {
                    return Err("duplicate icon");
                }
                if !self.pack.icons.contains_key(&ty) && self.pack.icons.len() >= 128 {
                    return Err("icon limit exceeded");
                }
                let image = self.files.image(&file).await?;
                let folded = file.to_ascii_lowercase();
                let base = self
                    .fitted
                    .entry((folded.clone(), 1))
                    .or_insert_with(|| fit_icon(&image, CAMEO))
                    .clone();
                if scale > 1 {
                    let s = i32::from(scale).min(crate::game::display::MAX_COMPACT_FACTOR);
                    let bounds = (CAMEO.0 * s, CAMEO.1 * s);
                    let hd = self
                        .fitted
                        .entry((folded, scale))
                        .or_insert_with(|| fit_icon(&image, bounds))
                        .clone();
                    self.pack.hd_icons.insert(ty, (hd, scale));
                } else {
                    self.pack.hd_icons.remove(&ty);
                }
                self.seen_icons.insert(ty);
                self.pack.icons.insert(ty, base);
            }
        }
        Ok(())
    }
}

fn manifest(bytes: &[u8]) -> Result<Manifest> {
    let m: Manifest = serde_json::from_slice(bytes).map_err(|_| "invalid manifest")?;
    if !matches!(m.version, 1 | 2) {
        return Err("unsupported pack version");
    }
    if m.entries.len() > MAX_ENTRIES {
        return Err("too many entries");
    }
    Ok(m)
}

/// Parse the same declarations for archive imports and directory staging.
fn package_entries(bytes: &[u8]) -> std::result::Result<(u32, Vec<Entry>), String> {
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("pack.json: expected a JSON object".into());
    }
    let manifest = manifest(bytes).map_err(|why| format!("pack.json: {why}"))?;
    if manifest.entries.is_empty() {
        return Err("pack.json needs at least one entry".into());
    }
    let entries = manifest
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
        .collect::<std::result::Result<Vec<_>, _>>()?;
    Ok((manifest.version, entries))
}

fn declared_files(
    entry: &Entry,
    version: u32,
    index: usize,
) -> std::result::Result<Vec<&str>, String> {
    entry
        .declared_files(version)
        .map_err(|why| format!("pack.json entry {}: {why}", index + 1))
}

impl Bundle {
    /// Validate declarations before enabling a mod. Type lookup and decoding
    /// still happen per entry, against the final rules of the selected map.
    pub(crate) fn check(&self) -> std::result::Result<(), String> {
        let bytes = self.get(MANIFEST).ok_or("Missing glasnost-art/pack.json")?;
        let (version, entries) = package_entries(bytes)?;
        for (i, entry) in entries.iter().enumerate() {
            for file in declared_files(entry, version, i)? {
                if self.get(file).is_none() {
                    return Err(format!("Missing art file: {file}"));
                }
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
    let (version, entries) = package_entries(&bytes)?;
    if version >= 2 {
        let mut v2_upgraded = false;
        files.enable_v2_budgets(&mut v2_upgraded);
    }
    let mut models = BTreeSet::new();
    for (i, entry) in entries.iter().enumerate() {
        let names = declared_files(entry, version, i)?;
        match entry {
            Entry::Model { .. } => {
                for name in names {
                    let error =
                        |why: &'static str| format!("{DIRECTORY}/{name} (entry {}): {why}", i + 1);
                    if models.insert(name.to_ascii_lowercase()) {
                        mesh::load_raw(&mut files, name).await.map_err(error)?;
                    }
                }
            }
            Entry::Icon { .. } | Entry::Sprite(_) => {
                let name = names[0];
                let error =
                    |why: &'static str| format!("{DIRECTORY}/{name} (entry {}): {why}", i + 1);
                // Images are cached, but each grid must fit the shared pixels.
                let image = files.image(name).await.map_err(error)?;
                if let Entry::Sprite(grid) = entry {
                    grid.cell_size(&image, version).map_err(error)?;
                }
            }
        }
    }
    Ok(())
}

const V1_SHEET_PIXELS: u64 = 4 * 1024 * 1024;
const HD_SHEET_PIXELS: u64 = 32 * 1024 * 1024;

struct LoadBudgets {
    model_pixels: u64,
    sheet_pixels: u64,
    v1_sheet_pixels: u64,
    v2_sheet_upgraded: bool,
    decode_pixels: u64,
    v1_decode_pixels: u64,
    v2_decode_upgraded: bool,
    triangles: usize,
    next_id: usize,
}

impl Default for LoadBudgets {
    fn default() -> Self {
        Self {
            model_pixels: 8 * 1024 * 1024,
            sheet_pixels: V1_SHEET_PIXELS,
            v1_sheet_pixels: V1_SHEET_PIXELS,
            v2_sheet_upgraded: false,
            decode_pixels: resources::PACK_PIXELS,
            v1_decode_pixels: resources::PACK_PIXELS,
            v2_decode_upgraded: false,
            triangles: resources::PACK_TRIANGLES,
            next_id: 0,
        }
    }
}

#[allow(clippy::too_many_arguments)]
async fn load_layer<'a>(
    mut files: Resources<'a>,
    layer_prefix: Option<&str>,
    log_warnings: bool,
    import: &'a Import,
    assets: &'a Assets,
    rules: Option<&'a SimRules>,
    budgets: &mut LoadBudgets,
    pack: &mut Pack,
    warnings: &mut Vec<String>,
) {
    let mut warn = |message: String| {
        let full = match layer_prefix {
            Some(name) => format!("{name}: {message}"),
            None => message,
        };
        if log_warnings {
            log::warn!("{full}");
        }
        warnings.push(full);
    };
    let manifest = match files.read(MANIFEST).await.and_then(|b| manifest(&b)) {
        Ok(m) => m,
        Err(e) => {
            warn(format!(
                "{DIRECTORY}/{MANIFEST} ignored ({e}), using original art"
            ));
            return;
        }
    };
    let version = manifest.version;
    let (start_decode, start_sheet) = if version >= 2 {
        if !budgets.v2_sheet_upgraded {
            budgets.sheet_pixels = budgets
                .sheet_pixels
                .saturating_add(HD_SHEET_PIXELS - V1_SHEET_PIXELS);
            budgets.v2_sheet_upgraded = true;
        }
        files = files.with_budgets(budgets.decode_pixels, budgets.triangles);
        files.enable_v2_budgets(&mut budgets.v2_decode_upgraded);
        (files.remaining_budgets().0, budgets.sheet_pixels)
    } else {
        let decode = budgets.decode_pixels.min(budgets.v1_decode_pixels);
        let sheet = budgets.sheet_pixels.min(budgets.v1_sheet_pixels);
        files = files.with_budgets(decode, budgets.triangles);
        (decode, sheet)
    };
    let mut layer_sheet = start_sheet;
    let mut loader = LayerLoader {
        files,
        layer: layer_prefix.map(Arc::<str>::from),
        version,
        import,
        assets,
        rules,
        fitted: BTreeMap::new(),
        raw_meshes: BTreeMap::new(),
        meshes: BTreeMap::new(),
        seen_models: BTreeSet::new(),
        seen_sprites: BTreeSet::new(),
        seen_icons: BTreeSet::new(),
        model_pixels: &mut budgets.model_pixels,
        sheet_pixels: &mut layer_sheet,
        pack,
    };
    let mut bad = 0;
    for (i, value) in manifest.entries.into_iter().enumerate() {
        let id = budgets.next_id;
        budgets.next_id += 1;
        let entry_num = i + 1;
        let (label, result) = match serde_json::from_str::<Entry>(value.get()) {
            Ok(entry) => (entry.label(), loader.install(id, entry_num, entry).await),
            Err(_) => ("unknown target".into(), Err("invalid entry fields")),
        };
        if let Err(e) = result {
            bad += 1;
            if bad <= MAX_WARNINGS {
                warn(format!(
                    "{DIRECTORY} entry {entry_num} skipped ({e}), keeping existing art ({label})"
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
    let (decode_pixels, triangles) = loader.files.remaining_budgets();
    budgets.triangles = triangles;
    if version >= 2 {
        budgets.decode_pixels = decode_pixels;
        budgets.sheet_pixels = layer_sheet;
    } else {
        let spent_decode = start_decode - decode_pixels;
        budgets.decode_pixels -= spent_decode;
        budgets.v1_decode_pixels -= spent_decode;
        let spent_sheet = start_sheet - layer_sheet;
        budgets.sheet_pixels -= spent_sheet;
        budgets.v1_sheet_pixels -= spent_sheet;
    }
}

pub(crate) async fn load(
    vfs: &Vfs,
    bundles: &[(String, Arc<Bundle>)],
    import: &Import,
    assets: &Assets,
    rules: Option<&SimRules>,
    warnings: &mut Vec<String>,
) -> Pack {
    let mut pack = Pack::default();
    let mut budgets = LoadBudgets::default();

    if bundles.is_empty() {
        let Some(picked) = Resources::picked(vfs) else {
            return pack;
        };
        load_layer(
            picked,
            None,
            true,
            import,
            assets,
            rules,
            &mut budgets,
            &mut pack,
            warnings,
        )
        .await;
        return pack;
    }

    let multi = bundles.len() > 1;
    for (name, bundle) in bundles {
        load_layer(
            Resources::bundled(bundle),
            multi.then_some(name.as_str()),
            false,
            import,
            assets,
            rules,
            &mut budgets,
            &mut pack,
            warnings,
        )
        .await;
    }
    pack
}
