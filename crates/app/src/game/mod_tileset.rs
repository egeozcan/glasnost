//! Presentation-only custom terrain tilesets, biomes, props, ambiance, and
//! map/generator biome bindings (`tilesets.json`).
//!
//! All data here is strictly client-side presentation: it never changes
//! simulation state, `.map` bytes, `map_id`, or multiplayer content offers.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::sync::Arc;

use glasnost_mapgen::BiomeSlug;
use glasnost_vfs::theater::Theater;
use image::{ImageFormat, RgbaImage};
use serde::Deserialize;
use serde::de::{self, DeserializeOwned, Deserializer, MapAccess, Visitor};
use serde_json::value::RawValue;

use super::mod_package::{ProviderId, Work, archive};

/// Maximum size in bytes of a mod's `tilesets.json` manifest (256 KiB).
pub const MAX_MANIFEST_BYTES: usize = 256 * 1024;
/// Maximum biomes per mod and combined across active mods.
pub const MAX_BIOMES: usize = 16;
/// Maximum `props.by_id` entries per biome.
pub const MAX_PROPS_BY_ID: usize = 64;
/// Maximum `map_bindings` entries per manifest.
pub const MAX_MAP_BINDINGS: usize = 128;
/// Maximum `generator_bindings` entries per manifest.
pub const MAX_GENERATOR_BINDINGS: usize = 64;

/// Active match pixel budget for tileset terrain & prop textures (8M px = 32 MiB RGBA).
pub const MAX_TILESET_PIXELS: u64 = 8 * 1024 * 1024;
/// Local library pixel budget for tileset textures across all installed packages (32M px = 128 MiB RGBA).
pub const LOCAL_MAX_TILESET_PIXELS: u64 = 32 * 1024 * 1024;

/// Maximum per-file raw byte size for `scale == 1` tileset textures (4 MiB).
pub const MAX_TILESET_IMAGE_BYTES_1X: usize = 4 * 1024 * 1024;
/// Maximum per-file raw byte size for `scale in 2..=4` tileset textures (8 MiB).
pub const MAX_TILESET_IMAGE_BYTES_HD: usize = 8 * 1024 * 1024;
/// Maximum texture side in physical pixels (2048x2048).
pub const MAX_TILESET_IMAGE_SIDE: u32 = 2048;
/// Maximum decoded pixels for a single tileset texture (2048x2048 = 4M px).
pub const MAX_TILESET_IMAGE_PIXELS: u64 = 2048 * 2048;

/// Terrain visual role in a custom biome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum TerrainRole {
    Clear,
    Rough,
    Sand,
    Green,
    Road,
    Water,
    Shore,
    Cliff,
    Ramp,
    Bridge,
}

impl TerrainRole {
    pub(crate) const ALL: [Self; 10] = [
        Self::Clear,
        Self::Rough,
        Self::Sand,
        Self::Green,
        Self::Road,
        Self::Water,
        Self::Shore,
        Self::Cliff,
        Self::Ramp,
        Self::Bridge,
    ];

    pub(crate) fn parse(s: &str) -> Option<Self> {
        match s {
            "clear" => Some(Self::Clear),
            "rough" => Some(Self::Rough),
            "sand" => Some(Self::Sand),
            "green" => Some(Self::Green),
            "road" => Some(Self::Road),
            "water" => Some(Self::Water),
            "shore" => Some(Self::Shore),
            "cliff" => Some(Self::Cliff),
            "ramp" => Some(Self::Ramp),
            "bridge" => Some(Self::Bridge),
            _ => None,
        }
    }

    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::Clear => "clear",
            Self::Rough => "rough",
            Self::Sand => "sand",
            Self::Green => "green",
            Self::Road => "road",
            Self::Water => "water",
            Self::Shore => "shore",
            Self::Cliff => "cliff",
            Self::Ramp => "ramp",
            Self::Bridge => "bridge",
        }
    }
}

/// Texture sampling mode for a terrain role layer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum TerrainMode {
    /// Seamless world-space tiling across `tile_cells` (`1..=4`) cells.
    Seamless { tile_cells: u8 },
    /// Variant sprite sheet of `columns x rows` (`columns*rows <= 64`) cells.
    Sheet { columns: u32, rows: u32 },
}

/// Validated terrain texture layer for one [`TerrainRole`].
#[derive(Clone, Debug)]
pub(crate) struct TerrainLayer {
    pub(crate) image: Arc<RgbaImage>,
    pub(crate) mode: TerrainMode,
    pub(crate) scale: u8,
    pub(crate) emissive: f32,
    pub(crate) shore_blend: f32,
    pub(crate) face_shade: f32,
}

impl TerrainLayer {
    pub(crate) fn is_hd(&self) -> bool {
        self.scale > 1
    }
}

/// Terrain role map for a biome.
#[derive(Clone, Debug, Default)]
pub(crate) struct BiomeTerrain {
    pub(crate) layers: BTreeMap<TerrainRole, TerrainLayer>,
}

impl BiomeTerrain {
    pub(crate) fn get(&self, role: TerrainRole) -> Option<&TerrainLayer> {
        self.layers.get(&role)
    }

    pub(crate) fn clear(&self) -> Option<&TerrainLayer> {
        self.get(TerrainRole::Clear)
    }

    pub(crate) fn water(&self) -> Option<&TerrainLayer> {
        self.get(TerrainRole::Water)
    }

    pub(crate) fn shore(&self) -> Option<&TerrainLayer> {
        self.get(TerrainRole::Shore)
    }

    pub(crate) fn first_layer(&self) -> Option<&TerrainLayer> {
        self.layers.values().next()
    }

    pub(crate) fn has_hd_art(&self) -> bool {
        self.layers.values().any(TerrainLayer::is_hd)
    }
}

/// Validated terrain prop override (trees, rocks, custom terrain objects).
#[derive(Clone, Debug)]
pub(crate) struct PropSpec {
    pub(crate) image: Arc<RgbaImage>,
    pub(crate) scale: u8,
    pub(crate) columns: u32,
    pub(crate) rows: u32,
    pub(crate) physical_size: (u32, u32),
    pub(crate) logical_size: (i32, i32),
    pub(crate) offset: [i32; 2],
    pub(crate) shadow: bool,
}

impl PropSpec {
    pub(crate) fn is_hd(&self) -> bool {
        self.scale > 1
    }

    pub(crate) fn frame_count(&self) -> usize {
        (self.columns * self.rows) as usize
    }
}

/// Prop override table for a biome.
#[derive(Clone, Debug, Default)]
pub(crate) struct BiomeProps {
    pub(crate) default_tree: Option<PropSpec>,
    pub(crate) default_prop: Option<PropSpec>,
    /// Case-folded uppercase terrain-object type ID -> prop override.
    pub(crate) by_id: BTreeMap<String, PropSpec>,
}

impl BiomeProps {
    pub(crate) fn has_hd_art(&self) -> bool {
        self.default_tree.as_ref().is_some_and(PropSpec::is_hd)
            || self.default_prop.as_ref().is_some_and(PropSpec::is_hd)
            || self.by_id.values().any(PropSpec::is_hd)
    }
}

/// Presentation-only lighting, saturation, fog, and minimap tinting for a biome.
#[derive(Clone, Debug)]
pub(crate) struct BiomeAmbiance {
    pub(crate) ambient_tint: [f32; 3],
    pub(crate) ambient_level: f32,
    pub(crate) ground_tint: [f32; 3],
    pub(crate) fog_color: [u8; 3],
    pub(crate) fog_strength: f32,
    pub(crate) palette_saturation: f32,
    pub(crate) minimap_colors: BTreeMap<TerrainRole, [u8; 3]>,
}

impl Default for BiomeAmbiance {
    fn default() -> Self {
        Self {
            ambient_tint: [1.0, 1.0, 1.0],
            ambient_level: 1.0,
            ground_tint: [1.0, 1.0, 1.0],
            fog_color: [0, 0, 0],
            fog_strength: 0.0,
            palette_saturation: 1.0,
            minimap_colors: BTreeMap::new(),
        }
    }
}

/// Complete validated custom biome definition.
#[derive(Clone, Debug)]
pub(crate) struct Biome {
    pub(crate) id: BiomeSlug,
    pub(crate) name: String,
    #[allow(dead_code)] // validated from manifest; constructed in mapview::tileset_apply tests
    pub(crate) base_theater: Option<String>,
    pub(crate) auto_apply_theaters: Vec<String>,
    pub(crate) terrain: BiomeTerrain,
    pub(crate) props: BiomeProps,
    pub(crate) ambiance: BiomeAmbiance,
    pub(crate) provider: ProviderId,
}

impl Biome {
    pub(crate) fn has_hd_art(&self) -> bool {
        self.terrain.has_hd_art() || self.props.has_hd_art()
    }
}

/// Kind of binding that selected or declared a biome.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) enum BiomeBindingKind {
    ExplicitUiOrLua,
    GeneratorBinding,
    MapLabel,
    MapHash,
    AutoApplyTheater,
}

impl BiomeBindingKind {
    /// Map labels and hashes share one key space. Only a resolution trace
    /// distinguishes a hash-shaped label from a content hash.
    pub(crate) fn is_map(self) -> bool {
        matches!(self, Self::MapLabel | Self::MapHash)
    }
}

/// Raw binding provenance preserved BEFORE `ModTilesets::order` biome
/// deduplication so `mod_tool check` can distinguish `won` > `shadowed`
/// (`superseded_by_binding` / `superseded_to_stock`) > `budget-skipped` > `unmatched`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct DeclaredBiomeBinding {
    pub(crate) declaring_provider: ProviderId,
    pub(crate) biome_id: BiomeSlug,
    pub(crate) kind: BiomeBindingKind,
    pub(crate) key: String,
    pub(crate) superseded_by_provider: Option<ProviderId>,
}

/// The exact declaration selected during generation, before the final biome lookup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct GeneratorBinding {
    pub(crate) key: String,
    pub(crate) declaring_provider: ProviderId,
    pub(crate) biome_id: BiomeSlug,
}

/// Exact design name first, then the supported aliases in lookup order.
pub(crate) fn generator_keys(design_name: &str) -> impl Iterator<Item = String> {
    let lower = design_name.to_ascii_lowercase();
    let stripped = lower.strip_prefix("mod ").map(str::to_owned);
    let prefixed = format!("mod {lower}");
    std::iter::once(lower)
        .chain(stripped)
        .chain(std::iter::once(prefixed))
}

/// Winning biome resolution trace recorded on each `Session` for `mod_tool check`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedBiomeTrace {
    pub(crate) declaring_provider: Option<ProviderId>,
    pub(crate) final_biome_provider: ProviderId,
    pub(crate) binding_kind_and_key: (BiomeBindingKind, String),
    pub(crate) biome_id: BiomeSlug,
    pub(crate) sampled_row: Option<usize>,
}

/// Per-package validated tileset layer retained on [`super::mod_package::ModPackage`].
#[derive(Clone, Debug)]
pub(crate) struct TilesetLayer {
    pub(crate) biomes: Vec<Arc<Biome>>,
    /// Case-folded map_id hash or canonical map label -> biome slug.
    pub(crate) map_bindings: BTreeMap<String, BiomeSlug>,
    /// Case-folded generator design name -> biome slug.
    pub(crate) generator_bindings: BTreeMap<String, BiomeSlug>,
    unique_pixels: u64,
}

impl TilesetLayer {
    pub(crate) fn unique_pixels(&self) -> u64 {
        self.unique_pixels
    }
}

/// Merged tileset & biome catalogue across ordered cosmetic providers.
#[derive(Clone, Debug, Default)]
pub(crate) struct ModTilesets {
    /// Deduplicated biomes in effective load order (later redefinition removes prior entry and pushes at the end).
    pub(crate) order: Vec<Arc<Biome>>,
    /// Fast lookup by slug.
    pub(crate) by_id: BTreeMap<BiomeSlug, Arc<Biome>>,
    /// Effective map bindings (`lowercase(map_label | map_id)` -> `(biome_id, declaring_provider)`).
    pub(crate) map_bindings: BTreeMap<String, (BiomeSlug, ProviderId)>,
    /// Effective generator bindings (`lowercase(design_name)` -> `(biome_id, declaring_provider)`).
    pub(crate) generator_bindings: BTreeMap<String, (BiomeSlug, ProviderId)>,
    /// Set only on a match's private presentation catalogue for a generated
    /// layout that was accepted on Auto and had no standalone Lua selection.
    pub(crate) selected_generator: Option<GeneratorBinding>,
    /// Raw binding declarations preserved BEFORE deduplication for `mod_tool check`.
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    pub(crate) declared_bindings: Vec<DeclaredBiomeBinding>,
}

impl ModTilesets {
    /// Merge ordered `(ProviderId, &TilesetLayer)` layers, recording pre-deduplication
    /// declaration provenance before deduplicating `order` and enforcing combined caps.
    pub(crate) fn merge(layers: &[(ProviderId, &TilesetLayer)]) -> Result<Self, String> {
        let mut order: Vec<Arc<Biome>> = Vec::new();
        let mut by_id: BTreeMap<BiomeSlug, Arc<Biome>> = BTreeMap::new();
        let mut map_bindings: BTreeMap<String, (BiomeSlug, ProviderId)> = BTreeMap::new();
        let mut generator_bindings: BTreeMap<String, (BiomeSlug, ProviderId)> = BTreeMap::new();
        let mut declared_bindings: Vec<DeclaredBiomeBinding> = Vec::new();

        for &(provider, layer) in layers {
            for biome in &layer.biomes {
                let mut cloned = (**biome).clone();
                cloned.provider = provider;
                let arc = Arc::new(cloned);

                // If redefining an existing biome ID, mark displaced auto_apply_theaters
                // declarations on that biome ID as superseded by this provider BEFORE
                // removing the prior entry from `order`.
                if by_id.contains_key(&arc.id) {
                    for decl in &mut declared_bindings {
                        if decl.kind == BiomeBindingKind::AutoApplyTheater
                            && decl.biome_id == arc.id
                            && decl.superseded_by_provider.is_none()
                        {
                            decl.superseded_by_provider = Some(provider);
                        }
                    }
                    order.retain(|existing| existing.id != arc.id);
                }

                for theater in &arc.auto_apply_theaters {
                    declared_bindings.push(DeclaredBiomeBinding {
                        declaring_provider: provider,
                        biome_id: arc.id.clone(),
                        kind: BiomeBindingKind::AutoApplyTheater,
                        key: theater.clone(),
                        superseded_by_provider: None,
                    });
                }

                by_id.insert(arc.id.clone(), arc.clone());
                order.push(arc);
            }

            for (key, slug) in &layer.map_bindings {
                let kind = if looks_like_map_hash(key) {
                    BiomeBindingKind::MapHash
                } else {
                    BiomeBindingKind::MapLabel
                };
                if map_bindings.contains_key(key) {
                    for decl in &mut declared_bindings {
                        if decl.kind.is_map()
                            && decl.key == *key
                            && decl.superseded_by_provider.is_none()
                        {
                            decl.superseded_by_provider = Some(provider);
                        }
                    }
                }
                declared_bindings.push(DeclaredBiomeBinding {
                    declaring_provider: provider,
                    biome_id: slug.clone(),
                    kind,
                    key: key.clone(),
                    superseded_by_provider: None,
                });
                map_bindings.insert(key.clone(), (slug.clone(), provider));
            }

            for (key, slug) in &layer.generator_bindings {
                if generator_bindings.contains_key(key) {
                    for decl in &mut declared_bindings {
                        if decl.kind == BiomeBindingKind::GeneratorBinding
                            && decl.key == *key
                            && decl.superseded_by_provider.is_none()
                        {
                            decl.superseded_by_provider = Some(provider);
                        }
                    }
                }
                declared_bindings.push(DeclaredBiomeBinding {
                    declaring_provider: provider,
                    biome_id: slug.clone(),
                    kind: BiomeBindingKind::GeneratorBinding,
                    key: key.clone(),
                    superseded_by_provider: None,
                });
                generator_bindings.insert(key.clone(), (slug.clone(), provider));
            }
        }

        if order.len() > MAX_BIOMES {
            return Err(format!("Tilesets: combined biomes exceed {MAX_BIOMES}"));
        }

        // Count unique decoded RGBA pixels across retained biomes.
        let mut seen_ptrs = BTreeSet::new();
        let mut unique_pixels = 0u64;
        let mut charge = |img: &Arc<RgbaImage>| {
            let ptr = Arc::as_ptr(img) as usize;
            if seen_ptrs.insert(ptr) {
                let (w, h) = img.dimensions();
                unique_pixels = unique_pixels.saturating_add(u64::from(w) * u64::from(h));
            }
        };
        for b in &order {
            for layer in b.terrain.layers.values() {
                charge(&layer.image);
            }
            if let Some(p) = &b.props.default_tree {
                charge(&p.image);
            }
            if let Some(p) = &b.props.default_prop {
                charge(&p.image);
            }
            for p in b.props.by_id.values() {
                charge(&p.image);
            }
        }
        if unique_pixels > MAX_TILESET_PIXELS {
            return Err(format!(
                "Tilesets: combined decoded textures exceed {}M pixel budget",
                MAX_TILESET_PIXELS / (1024 * 1024)
            ));
        }

        Ok(Self {
            order,
            by_id,
            map_bindings,
            generator_bindings,
            selected_generator: None,
            declared_bindings,
        })
    }

    /// Look up a `generator_bindings` entry matching either exact normalized
    /// `design_name` or with `"Mod "` stripped/prefixed.
    pub(crate) fn generator_binding(&self, design_name: &str) -> Option<GeneratorBinding> {
        generator_keys(design_name).find_map(|key| {
            let (slug, provider) = self.generator_bindings.get(&key)?;
            self.by_id.contains_key(slug).then(|| GeneratorBinding {
                key,
                declaring_provider: *provider,
                biome_id: slug.clone(),
            })
        })
    }

    /// Deterministic 5-step biome precedence (Section 0.2):
    /// 1. Explicit `selected_biome` (if absent in `by_id`, emits warning & falls back to stock theater).
    /// 2. If `!decline_ambiguous_biome` and `map_label` is `Some`: exact `map_bindings[lowercase(label)]`.
    /// 3. If `!decline_ambiguous_biome`: exact `map_bindings[lowercase(map_id)]`.
    /// 4. `auto_apply_theaters` scanning deduplicated `order` (last matching active biome wins).
    /// 5. `None` (stock theater).
    pub(crate) fn resolve_biome(
        &self,
        selected_biome: Option<&BiomeSlug>,
        map_label: Option<&str>,
        map_id: &str,
        theater_id: &str,
        decline_ambiguous_biome: bool,
        sampled_row: Option<usize>,
    ) -> (Option<(Arc<Biome>, ResolvedBiomeTrace)>, Option<String>) {
        // Step 1: Explicit selected biome (UI override > standalone Lua > generator binding).
        if let Some(slug) = selected_biome {
            return if let Some(biome) = self.by_id.get(slug) {
                let trace = ResolvedBiomeTrace {
                    declaring_provider: None,
                    final_biome_provider: biome.provider,
                    binding_kind_and_key: (
                        BiomeBindingKind::ExplicitUiOrLua,
                        slug.as_str().to_owned(),
                    ),
                    biome_id: biome.id.clone(),
                    sampled_row,
                };
                (Some((biome.clone(), trace)), None)
            } else {
                (
                    None,
                    Some(format!(
                        "Selected biome '{}' is not provided by active mods; using stock theater.",
                        slug.as_str()
                    )),
                )
            };
        }

        // Step 2: Map label binding (unless declined due to installed/packaged label collision).
        if !decline_ambiguous_biome && let Some(label) = map_label {
            let key = label.to_ascii_lowercase();
            if let Some((slug, declaring_provider)) = self.map_bindings.get(&key)
                && let Some(biome) = self.by_id.get(slug)
            {
                let trace = ResolvedBiomeTrace {
                    declaring_provider: Some(*declaring_provider),
                    final_biome_provider: biome.provider,
                    binding_kind_and_key: (BiomeBindingKind::MapLabel, key),
                    biome_id: biome.id.clone(),
                    sampled_row,
                };
                return (Some((biome.clone(), trace)), None);
            }
        }

        // Step 3: Map content-hash binding.
        if !decline_ambiguous_biome {
            let key = map_id.to_ascii_lowercase();
            if let Some((slug, declaring_provider)) = self.map_bindings.get(&key)
                && let Some(biome) = self.by_id.get(slug)
            {
                let trace = ResolvedBiomeTrace {
                    declaring_provider: Some(*declaring_provider),
                    final_biome_provider: biome.provider,
                    binding_kind_and_key: (BiomeBindingKind::MapHash, key),
                    biome_id: biome.id.clone(),
                    sampled_row,
                };
                return (Some((biome.clone(), trace)), None);
            }
        }

        // Step 4: Last matching active biome in deduplicated `order` with `auto_apply_theaters`.
        let theater_lower = theater_id.to_ascii_lowercase();
        for biome in self.order.iter().rev() {
            if biome
                .auto_apply_theaters
                .iter()
                .any(|t| t.eq_ignore_ascii_case(&theater_lower))
            {
                let trace = ResolvedBiomeTrace {
                    declaring_provider: Some(biome.provider),
                    final_biome_provider: biome.provider,
                    binding_kind_and_key: (BiomeBindingKind::AutoApplyTheater, theater_lower),
                    biome_id: biome.id.clone(),
                    sampled_row,
                };
                return (Some((biome.clone(), trace)), None);
            }
        }

        // Step 5: Stock theater.
        (None, None)
    }
}

fn looks_like_map_hash(key: &str) -> bool {
    key.strip_prefix("map-")
        .is_some_and(|hex| hex.len() == 16 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
}

// ---------------------------------------------------------------------------
// Strict raw-JSON parsing & validation
// ---------------------------------------------------------------------------

fn present<'de, T: Deserialize<'de>, D: Deserializer<'de>>(d: D) -> Result<Option<T>, D::Error> {
    T::deserialize(d).map(Some)
}

fn format_json_error(e: &serde_json::Error) -> String {
    let detail = e.to_string();
    let reason = if detail.starts_with("duplicate field") {
        "duplicate field"
    } else if detail.starts_with("missing field") {
        "missing required field"
    } else if detail.starts_with("unknown field") {
        "unknown field"
    } else if e.is_data() {
        "wrong field type or value"
    } else {
        "invalid JSON"
    };
    format!("line {}, column {}: {reason}", e.line(), e.column())
}

fn parse_json_object<T: DeserializeOwned>(raw: &RawValue) -> Result<T, String> {
    let bytes = raw.get().as_bytes();
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a JSON object".into());
    }
    serde_json::from_slice(bytes).map_err(|e| format_json_error(&e))
}

fn valid_prop_id(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=64).contains(&bytes.len())
        && bytes[0] != b' '
        && bytes[bytes.len() - 1] != b' '
        && bytes.iter().all(|b| (0x20..=0x7E).contains(b))
}

fn valid_binding_key(s: &str) -> bool {
    let bytes = s.as_bytes();
    (1..=96).contains(&bytes.len())
        && bytes[0] != b' '
        && bytes[bytes.len() - 1] != b' '
        && bytes.iter().all(|b| (0x20..=0x7E).contains(b))
}

fn parse_theater_id(s: &str, ctx: &str) -> Result<String, String> {
    let t = Theater::from_identifier(s.as_bytes()).ok_or_else(|| {
        format!(
            "{ctx}: unknown theater '{s}' (use temperate, snow, urban, desert, newurban or lunar)"
        )
    })?;
    Ok(t.identifier().to_ascii_lowercase())
}

fn image_format_and_ext(path: &str) -> Result<(ImageFormat, &'static str), String> {
    archive::key(path)?;
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        Ok((ImageFormat::Png, ".png"))
    } else if lower.ends_with(".webp") {
        Ok((ImageFormat::WebP, ".webp"))
    } else if lower.ends_with(".jpg") {
        Ok((ImageFormat::Jpeg, ".jpg"))
    } else if lower.ends_with(".jpeg") {
        Ok((ImageFormat::Jpeg, ".jpeg"))
    } else {
        Err(format!(
            "expected a .png, .webp, .jpg or .jpeg image: {path}"
        ))
    }
}

fn image_max_bytes(scale: u8) -> usize {
    if scale <= 1 {
        MAX_TILESET_IMAGE_BYTES_1X
    } else {
        MAX_TILESET_IMAGE_BYTES_HD
    }
}

struct StrictStringMap {
    section: &'static str,
    max_entries: usize,
}

impl<'de> de::DeserializeSeed<'de> for StrictStringMap {
    type Value = Vec<(String, String)>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for StrictStringMap {
    type Value = Vec<(String, String)>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a JSON object for {}", self.section)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        while let Some((key, val)) = map.next_entry::<String, String>()? {
            if out.len() >= self.max_entries {
                return Err(de::Error::custom(format!(
                    "{}: use at most {} entries",
                    self.section, self.max_entries
                )));
            }
            if !valid_binding_key(&key) {
                return Err(de::Error::custom(format!("{}: invalid key", self.section)));
            }
            if !seen.insert(key.to_ascii_lowercase()) {
                return Err(de::Error::custom(format!(
                    "{}: duplicate key (case-insensitive)",
                    self.section
                )));
            }
            out.push((key, val));
        }
        Ok(out)
    }
}

struct StrictRawObjectMap {
    section: &'static str,
    max_entries: usize,
}

impl<'de> de::DeserializeSeed<'de> for StrictRawObjectMap {
    type Value = Vec<(String, Box<RawValue>)>;

    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_map(self)
    }
}

impl<'de> Visitor<'de> for StrictRawObjectMap {
    type Value = Vec<(String, Box<RawValue>)>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a JSON object for {}", self.section)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut out = Vec::new();
        let mut seen = BTreeSet::new();
        while let Some((key, val)) = map.next_entry::<String, Box<RawValue>>()? {
            if out.len() >= self.max_entries {
                return Err(de::Error::custom(format!(
                    "{}: use at most {} entries",
                    self.section, self.max_entries
                )));
            }
            if !seen.insert(key.to_ascii_lowercase()) {
                return Err(de::Error::custom(format!(
                    "{}: duplicate key (case-insensitive)",
                    self.section
                )));
            }
            out.push((key, val));
        }
        Ok(out)
    }
}

fn parse_strict_raw_map(
    raw: &RawValue,
    section: &'static str,
    max_entries: usize,
) -> Result<Vec<(String, Box<RawValue>)>, String> {
    let bytes = raw.get().as_bytes();
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err(format!("{section}: expected a JSON object"));
    }
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let out = de::DeserializeSeed::deserialize(
        StrictRawObjectMap {
            section,
            max_entries,
        },
        &mut de,
    )
    .map_err(|e| format_json_error(&e))?;
    de.end().map_err(|e| format_json_error(&e))?;
    Ok(out)
}

struct RawTilesetManifest {
    schema: u32,
    biomes: Vec<Box<RawValue>>,
    map_bindings: Vec<(String, String)>,
    generator_bindings: Vec<(String, String)>,
}

struct RawTilesetManifestVisitor;

impl<'de> Visitor<'de> for RawTilesetManifestVisitor {
    type Value = RawTilesetManifest;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "a tilesets.json object")
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<Self::Value, A::Error> {
        let mut schema = None;
        let mut biomes = None;
        let mut map_bindings = None;
        let mut generator_bindings = None;
        let mut seen = BTreeSet::new();
        while let Some(key) = map.next_key::<String>()? {
            if !seen.insert(key.to_ascii_lowercase()) {
                return Err(de::Error::custom("duplicate field"));
            }
            match key.as_str() {
                "schema" => schema = Some(map.next_value::<u32>()?),
                "biomes" => {
                    let list: Vec<Box<RawValue>> = map.next_value()?;
                    if list.is_empty() || list.len() > MAX_BIOMES {
                        return Err(de::Error::custom(format!(
                            "biomes: declare 1-{MAX_BIOMES} biomes"
                        )));
                    }
                    biomes = Some(list);
                }
                "map_bindings" => {
                    map_bindings = Some(map.next_value_seed(StrictStringMap {
                        section: "map_bindings",
                        max_entries: MAX_MAP_BINDINGS,
                    })?);
                }
                "generator_bindings" => {
                    generator_bindings = Some(map.next_value_seed(StrictStringMap {
                        section: "generator_bindings",
                        max_entries: MAX_GENERATOR_BINDINGS,
                    })?);
                }
                _ => {
                    return Err(de::Error::custom(
                        "unknown field (expected schema, biomes, map_bindings or generator_bindings)",
                    ));
                }
            }
        }
        let schema = schema.ok_or_else(|| de::Error::missing_field("schema"))?;
        let biomes = biomes.ok_or_else(|| de::Error::missing_field("biomes"))?;
        Ok(RawTilesetManifest {
            schema,
            biomes,
            map_bindings: map_bindings.unwrap_or_default(),
            generator_bindings: generator_bindings.unwrap_or_default(),
        })
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBiomeSpec {
    id: String,
    name: String,
    #[serde(default, deserialize_with = "present")]
    base_theater: Option<String>,
    #[serde(default, deserialize_with = "present")]
    auto_apply_theaters: Option<Vec<String>>,
    #[serde(default, deserialize_with = "present")]
    terrain: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    props: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    ambiance: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTerrainLayer {
    file: String,
    mode: String,
    #[serde(default, deserialize_with = "present")]
    tile_cells: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    columns: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    rows: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    scale: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    emissive: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    shore_blend: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    face_shade: Option<f32>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawPropSpec {
    file: String,
    #[serde(default, deserialize_with = "present")]
    scale: Option<u8>,
    #[serde(default, deserialize_with = "present")]
    columns: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    rows: Option<u32>,
    #[serde(default, deserialize_with = "present")]
    offset: Option<[i32; 2]>,
    #[serde(default, deserialize_with = "present")]
    shadow: Option<bool>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBiomeProps {
    #[serde(default, deserialize_with = "present")]
    default_tree: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    default_prop: Option<Box<RawValue>>,
    #[serde(default, deserialize_with = "present")]
    by_id: Option<Box<RawValue>>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawBiomeAmbiance {
    #[serde(default, deserialize_with = "present")]
    ambient_tint: Option<[f32; 3]>,
    #[serde(default, deserialize_with = "present")]
    ambient_level: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    ground_tint: Option<[f32; 3]>,
    #[serde(default, deserialize_with = "present")]
    fog_color: Option<[u8; 3]>,
    #[serde(default, deserialize_with = "present")]
    fog_strength: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    palette_saturation: Option<f32>,
    #[serde(default, deserialize_with = "present")]
    minimap_colors: Option<Box<RawValue>>,
}

struct ParsedTerrainLayer {
    file: String,
    mode: TerrainMode,
    scale: u8,
    emissive: f32,
    shore_blend: f32,
    face_shade: f32,
}

struct ParsedPropSpec {
    file: String,
    scale: u8,
    columns: u32,
    rows: u32,
    offset: [i32; 2],
    shadow: bool,
}

struct ParsedBiome {
    id: BiomeSlug,
    name: String,
    base_theater: Option<String>,
    auto_apply_theaters: Vec<String>,
    terrain: BTreeMap<TerrainRole, ParsedTerrainLayer>,
    default_tree: Option<ParsedPropSpec>,
    default_prop: Option<ParsedPropSpec>,
    props_by_id: BTreeMap<String, ParsedPropSpec>,
    ambiance: BiomeAmbiance,
}

struct ParsedTilesetManifest {
    biomes: Vec<ParsedBiome>,
    map_bindings: BTreeMap<String, BiomeSlug>,
    generator_bindings: BTreeMap<String, BiomeSlug>,
}

fn parse_prop_spec(raw: &RawValue, ctx: &str) -> Result<ParsedPropSpec, String> {
    let spec: RawPropSpec = parse_json_object(raw).map_err(|w| format!("{ctx}: {w}"))?;
    image_format_and_ext(&spec.file).map_err(|w| format!("{ctx}: {w}"))?;
    let scale = spec.scale.unwrap_or(1);
    if !(1..=4).contains(&scale) {
        return Err(format!("{ctx}: scale must be 1-4"));
    }
    let columns = spec.columns.unwrap_or(1);
    let rows = spec.rows.unwrap_or(1);
    if !(1..=16).contains(&columns) || !(1..=16).contains(&rows) || columns * rows > 64 {
        return Err(format!(
            "{ctx}: columns and rows must be 1-16 with at most 64 cells"
        ));
    }
    let offset = spec.offset.unwrap_or([0, 0]);
    if offset.iter().any(|v| v.unsigned_abs() > 512) {
        return Err(format!("{ctx}: offset must be within -512..=512"));
    }
    Ok(ParsedPropSpec {
        file: spec.file,
        scale,
        columns,
        rows,
        offset,
        shadow: spec.shadow.unwrap_or(true),
    })
}

fn validate_tint_rgb(rgb: [f32; 3], field: &str, ctx: &str) -> Result<(), String> {
    if rgb
        .iter()
        .any(|v| !v.is_finite() || !(0.2..=2.0).contains(v))
    {
        return Err(format!("{ctx}: {field} components must be 0.2..=2.0"));
    }
    Ok(())
}

fn parse_manifest(bytes: &[u8]) -> Result<ParsedTilesetManifest, String> {
    if bytes.len() > MAX_MANIFEST_BYTES {
        return Err(format!("exceeds {MAX_MANIFEST_BYTES} bytes"));
    }
    if !bytes.trim_ascii_start().starts_with(b"{") {
        return Err("expected a JSON object".into());
    }
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let raw = de
        .deserialize_map(RawTilesetManifestVisitor)
        .map_err(|e| format_json_error(&e))?;
    de.end().map_err(|e| format_json_error(&e))?;
    if raw.schema != 1 {
        return Err("expected schema 1".into());
    }

    let mut declared_ids: BTreeSet<BiomeSlug> = BTreeSet::new();
    let mut biomes = Vec::with_capacity(raw.biomes.len());
    for (i, val) in raw.biomes.iter().enumerate() {
        let ctx = format!("biomes[{}]", i + 1);
        let spec: RawBiomeSpec = parse_json_object(val).map_err(|w| format!("{ctx}: {w}"))?;
        let id = BiomeSlug::parse(&spec.id).map_err(|w| format!("{ctx}.id: {w}"))?;
        if !declared_ids.insert(id.clone()) {
            return Err(format!("{ctx}: duplicate biome id '{}'", id.as_str()));
        }
        if !glasnost_net::lobby::content::valid_label(&spec.name, 24) {
            return Err(format!(
                "{ctx}.name: use 1-24 letters, digits, spaces or simple punctuation"
            ));
        }
        let base_theater = spec
            .base_theater
            .as_deref()
            .map(|t| parse_theater_id(t, &format!("{ctx}.base_theater")))
            .transpose()?;
        let mut auto_apply_theaters = Vec::new();
        let mut seen_theaters = BTreeSet::new();
        if let Some(list) = spec.auto_apply_theaters {
            for t in list {
                let norm = parse_theater_id(&t, &format!("{ctx}.auto_apply_theaters"))?;
                if !seen_theaters.insert(norm.clone()) {
                    return Err(format!(
                        "{ctx}.auto_apply_theaters: duplicate theater '{t}'"
                    ));
                }
                auto_apply_theaters.push(norm);
            }
        }

        let mut terrain = BTreeMap::new();
        if let Some(raw_terrain) = spec.terrain {
            let entries = parse_strict_raw_map(&raw_terrain, "terrain", TerrainRole::ALL.len())
                .map_err(|w| format!("{ctx}.{w}"))?;
            for (role_key, layer_raw) in entries {
                let Some(role) = TerrainRole::parse(&role_key) else {
                    return Err(format!("{ctx}.terrain: unknown terrain role '{role_key}'"));
                };
                let l_ctx = format!("{ctx}.terrain.{role_key}");
                let layer: RawTerrainLayer =
                    parse_json_object(&layer_raw).map_err(|w| format!("{l_ctx}: {w}"))?;
                image_format_and_ext(&layer.file).map_err(|w| format!("{l_ctx}: {w}"))?;
                let mode = match layer.mode.as_str() {
                    "seamless" => {
                        if layer.columns.is_some() || layer.rows.is_some() {
                            return Err(format!(
                                "{l_ctx}: seamless terrain forbids columns and rows"
                            ));
                        }
                        let tile_cells = layer.tile_cells.unwrap_or(1);
                        if !(1..=4).contains(&tile_cells) {
                            return Err(format!("{l_ctx}: tile_cells must be 1-4"));
                        }
                        TerrainMode::Seamless { tile_cells }
                    }
                    "sheet" => {
                        if layer.tile_cells.is_some() {
                            return Err(format!("{l_ctx}: sheet terrain forbids tile_cells"));
                        }
                        let columns = layer
                            .columns
                            .ok_or_else(|| format!("{l_ctx}: sheet terrain requires columns"))?;
                        let rows = layer
                            .rows
                            .ok_or_else(|| format!("{l_ctx}: sheet terrain requires rows"))?;
                        if !(1..=16).contains(&columns)
                            || !(1..=16).contains(&rows)
                            || columns * rows > 64
                        {
                            return Err(format!(
                                "{l_ctx}: columns and rows must be 1-16 with at most 64 cells"
                            ));
                        }
                        TerrainMode::Sheet { columns, rows }
                    }
                    _ => return Err(format!("{l_ctx}: mode must be 'seamless' or 'sheet'")),
                };
                let scale = layer.scale.unwrap_or(1);
                if !(1..=4).contains(&scale) {
                    return Err(format!("{l_ctx}: scale must be 1-4"));
                }
                let emissive = layer.emissive.unwrap_or(0.0);
                if !emissive.is_finite() || !(0.0..=1.0).contains(&emissive) {
                    return Err(format!("{l_ctx}: emissive must be 0.0..=1.0"));
                }
                let shore_blend = layer.shore_blend.unwrap_or(0.5);
                if !shore_blend.is_finite() || !(0.0..=1.0).contains(&shore_blend) {
                    return Err(format!("{l_ctx}: shore_blend must be 0.0..=1.0"));
                }
                let face_shade = layer.face_shade.unwrap_or(0.7);
                if !face_shade.is_finite() || !(0.2..=1.0).contains(&face_shade) {
                    return Err(format!("{l_ctx}: face_shade must be 0.2..=1.0"));
                }
                terrain.insert(
                    role,
                    ParsedTerrainLayer {
                        file: layer.file,
                        mode,
                        scale,
                        emissive,
                        shore_blend,
                        face_shade,
                    },
                );
            }
        }

        let mut default_tree = None;
        let mut default_prop = None;
        let mut props_by_id = BTreeMap::new();
        if let Some(raw_props) = spec.props {
            let p_ctx = format!("{ctx}.props");
            let p: RawBiomeProps =
                parse_json_object(&raw_props).map_err(|w| format!("{p_ctx}: {w}"))?;
            if let Some(rt) = p.default_tree {
                default_tree = Some(parse_prop_spec(&rt, &format!("{p_ctx}.default_tree"))?);
            }
            if let Some(rp) = p.default_prop {
                default_prop = Some(parse_prop_spec(&rp, &format!("{p_ctx}.default_prop"))?);
            }
            if let Some(by_id_raw) = p.by_id {
                let entries = parse_strict_raw_map(&by_id_raw, "by_id", MAX_PROPS_BY_ID)
                    .map_err(|w| format!("{p_ctx}.{w}"))?;
                for (id_key, val_raw) in entries {
                    if !valid_prop_id(&id_key) {
                        return Err(format!(
                            "{p_ctx}.by_id: invalid terrain object id '{id_key}'"
                        ));
                    }
                    let upper = id_key.to_ascii_uppercase();
                    let parsed_prop =
                        parse_prop_spec(&val_raw, &format!("{p_ctx}.by_id.{id_key}"))?;
                    props_by_id.insert(upper, parsed_prop);
                }
            }
        }

        let mut ambiance = BiomeAmbiance::default();
        if let Some(raw_amb) = spec.ambiance {
            let a_ctx = format!("{ctx}.ambiance");
            let a: RawBiomeAmbiance =
                parse_json_object(&raw_amb).map_err(|w| format!("{a_ctx}: {w}"))?;
            if let Some(t) = a.ambient_tint {
                validate_tint_rgb(t, "ambient_tint", &a_ctx)?;
                ambiance.ambient_tint = t;
            }
            if let Some(lvl) = a.ambient_level {
                if !lvl.is_finite() || !(0.2..=2.0).contains(&lvl) {
                    return Err(format!("{a_ctx}: ambient_level must be 0.2..=2.0"));
                }
                ambiance.ambient_level = lvl;
            }
            if let Some(t) = a.ground_tint {
                validate_tint_rgb(t, "ground_tint", &a_ctx)?;
                ambiance.ground_tint = t;
            }
            if let Some(c) = a.fog_color {
                ambiance.fog_color = c;
            }
            if let Some(s) = a.fog_strength {
                if !s.is_finite() || !(0.0..=0.8).contains(&s) {
                    return Err(format!("{a_ctx}: fog_strength must be 0.0..=0.8"));
                }
                ambiance.fog_strength = s;
            }
            if let Some(sat) = a.palette_saturation {
                if !sat.is_finite() || !(0.0..=2.0).contains(&sat) {
                    return Err(format!("{a_ctx}: palette_saturation must be 0.0..=2.0"));
                }
                ambiance.palette_saturation = sat;
            }
            if let Some(mm_raw) = a.minimap_colors {
                let entries =
                    parse_strict_raw_map(&mm_raw, "minimap_colors", TerrainRole::ALL.len())
                        .map_err(|w| format!("{a_ctx}.{w}"))?;
                for (role_key, color_raw) in entries {
                    let Some(role) = TerrainRole::parse(&role_key) else {
                        return Err(format!(
                            "{a_ctx}.minimap_colors: unknown terrain role '{role_key}'"
                        ));
                    };
                    let rgb: [u8; 3] = serde_json::from_str(color_raw.get()).map_err(|e| {
                        format!(
                            "{a_ctx}.minimap_colors.{role_key}: {}",
                            format_json_error(&e)
                        )
                    })?;
                    ambiance.minimap_colors.insert(role, rgb);
                }
            }
        }

        biomes.push(ParsedBiome {
            id,
            name: spec.name,
            base_theater,
            auto_apply_theaters,
            terrain,
            default_tree,
            default_prop,
            props_by_id,
            ambiance,
        });
    }

    let mut map_bindings = BTreeMap::new();
    for (key, slug_str) in raw.map_bindings {
        let slug = BiomeSlug::parse(&slug_str).map_err(|w| format!("map_bindings.{key}: {w}"))?;
        if !declared_ids.contains(&slug) {
            return Err(format!(
                "map_bindings.{key}: biome '{}' is not declared in this manifest's biomes",
                slug.as_str()
            ));
        }
        map_bindings.insert(key.to_ascii_lowercase(), slug);
    }

    let mut generator_bindings = BTreeMap::new();
    for (key, slug_str) in raw.generator_bindings {
        let slug =
            BiomeSlug::parse(&slug_str).map_err(|w| format!("generator_bindings.{key}: {w}"))?;
        if !declared_ids.contains(&slug) {
            return Err(format!(
                "generator_bindings.{key}: biome '{}' is not declared in this manifest's biomes",
                slug.as_str()
            ));
        }
        generator_bindings.insert(key.to_ascii_lowercase(), slug);
    }

    Ok(ParsedTilesetManifest {
        biomes,
        map_bindings,
        generator_bindings,
    })
}

/// Return deduplicated, declaration-ordered image file paths referenced by a
/// `tilesets.json` manifest (shared by `pack.rs` and package import).
#[cfg(all(test, not(target_arch = "wasm32")))]
pub(crate) fn referenced_files(bytes: &[u8]) -> Result<Vec<String>, String> {
    Ok(referenced_files_with_limits(bytes)?
        .into_iter()
        .map(|(path, _)| path)
        .collect())
}

/// Return deduplicated `(path, max_bytes)` pairs for every image referenced by
/// a `tilesets.json` manifest.
#[cfg(not(target_arch = "wasm32"))]
pub(crate) fn referenced_files_with_limits(bytes: &[u8]) -> Result<Vec<(String, usize)>, String> {
    let parsed = parse_manifest(bytes)?;
    let mut order: Vec<(String, String)> = Vec::new();
    let mut limits: BTreeMap<String, usize> = BTreeMap::new();
    let mut record = |file: &str, scale: u8| -> Result<(), String> {
        let key = archive::key(file)?;
        let max_bytes = image_max_bytes(scale);
        if let Some(existing) = limits.get_mut(&key) {
            *existing = (*existing).min(max_bytes);
        } else {
            limits.insert(key.clone(), max_bytes);
            order.push((key, file.to_owned()));
        }
        Ok(())
    };
    for b in &parsed.biomes {
        for layer in b.terrain.values() {
            record(&layer.file, layer.scale)?;
        }
        if let Some(p) = &b.default_tree {
            record(&p.file, p.scale)?;
        }
        if let Some(p) = &b.default_prop {
            record(&p.file, p.scale)?;
        }
        for p in b.props_by_id.values() {
            record(&p.file, p.scale)?;
        }
    }
    Ok(order
        .into_iter()
        .map(|(key, path)| (path, limits[&key]))
        .collect())
}

/// Validated `(physical_size, logical_size)` cell dimensions for a prop sprite sheet.
type PropCellDimensions = ((u32, u32), (i32, i32));

fn validate_prop_dimensions(
    image: &RgbaImage,
    p: &ParsedPropSpec,
    ctx: &str,
) -> Result<PropCellDimensions, String> {
    let (w, h) = image.dimensions();
    if !w.is_multiple_of(p.columns) || !h.is_multiple_of(p.rows) {
        return Err(format!("{ctx}: grid must divide image dimensions exactly"));
    }
    let (cw, ch) = (w / p.columns, h / p.rows);
    if cw > 512 || ch > 512 {
        return Err(format!("{ctx}: prop cell exceeds 512x512 physical pixels"));
    }
    let s = u32::from(p.scale);
    if !cw.is_multiple_of(s) || !ch.is_multiple_of(s) {
        return Err(format!("{ctx}: cell dimensions must be divisible by scale"));
    }
    let (lw, lh) = (cw / s, ch / s);
    if lw == 0 || lh == 0 || lw > 256 || lh > 256 {
        return Err(format!("{ctx}: logical prop cell must be 1-256 pixels"));
    }
    Ok(((cw, ch), (lw as i32, lh as i32)))
}

fn validate_terrain_dimensions(
    image: &RgbaImage,
    layer: &ParsedTerrainLayer,
    ctx: &str,
) -> Result<(), String> {
    let (w, h) = image.dimensions();
    if w == 0 || h == 0 || w > MAX_TILESET_IMAGE_SIDE || h > MAX_TILESET_IMAGE_SIDE {
        return Err(format!(
            "{ctx}: texture dimensions must be 1..={MAX_TILESET_IMAGE_SIDE}"
        ));
    }
    if let TerrainMode::Sheet { columns, rows } = layer.mode {
        if !w.is_multiple_of(columns) || !h.is_multiple_of(rows) {
            return Err(format!("{ctx}: grid must divide image dimensions exactly"));
        }
        let (cw, ch) = (w / columns, h / rows);
        let s = u32::from(layer.scale);
        if !cw.is_multiple_of(s) || !ch.is_multiple_of(s) {
            return Err(format!("{ctx}: cell dimensions must be divisible by scale"));
        }
        if cw / s == 0 || ch / s == 0 {
            return Err(format!("{ctx}: logical cell dimensions must be positive"));
        }
    }
    Ok(())
}

/// Load and validate a `tilesets.json` manifest and all referenced images from
/// an archive, enforcing pre-decode pixel budgets before full allocation.
pub(in crate::game) async fn load_from_archive(
    manifest_bytes: &[u8],
    files: &mut archive::Files,
    prior_pixels: u64,
    pixel_limit: u64,
    work: &mut Work,
) -> Result<TilesetLayer, String> {
    let parsed = parse_manifest(manifest_bytes)?;
    let mut decoded: BTreeMap<String, (usize, Arc<RgbaImage>)> = BTreeMap::new();
    let mut pkg_pixels = 0u64;
    let mut total_pixels = prior_pixels;

    #[allow(clippy::too_many_arguments)]
    async fn fetch_image(
        file: &str,
        scale: u8,
        ctx: &str,
        files: &mut archive::Files,
        decoded: &mut BTreeMap<String, (usize, Arc<RgbaImage>)>,
        pkg_pixels: &mut u64,
        total_pixels: &mut u64,
        pixel_limit: u64,
        work: &mut Work,
    ) -> Result<Arc<RgbaImage>, String> {
        let (format, ext) = image_format_and_ext(file).map_err(|w| format!("{ctx}: {w}"))?;
        let key = archive::key(file).map_err(|w| format!("{ctx}: {w}"))?;
        let max_bytes = image_max_bytes(scale);
        if let Some((byte_len, existing)) = decoded.get(&key) {
            if *byte_len > max_bytes {
                return Err(format!("{ctx}: {file} exceeds {max_bytes} bytes"));
            }
            return Ok(existing.clone());
        }
        let data = files.take(file, ext).map_err(|w| format!("{ctx}: {w}"))?;
        if data.len() > max_bytes {
            return Err(format!("{ctx}: {file} exceeds {max_bytes} bytes"));
        }
        work.checkpoint(data.len()).await?;
        let remaining = MAX_TILESET_PIXELS
            .saturating_sub(*pkg_pixels)
            .min(pixel_limit.saturating_sub(*total_pixels));
        if remaining == 0 {
            return Err(format!("{ctx}: tileset pixel budget exceeded"));
        }
        let cap = MAX_TILESET_IMAGE_PIXELS.min(remaining);
        let img = crate::art::decode_mod_image(&data, format, cap, MAX_TILESET_IMAGE_SIDE)
            .map_err(|w| format!("{ctx}: {w}"))?;
        let px = u64::from(img.width()) * u64::from(img.height());
        *pkg_pixels = pkg_pixels.saturating_add(px);
        *total_pixels = total_pixels.saturating_add(px);
        decoded.insert(key, (data.len(), img.clone()));
        Ok(img)
    }

    #[allow(clippy::too_many_arguments)]
    async fn build_prop(
        p: ParsedPropSpec,
        ctx: &str,
        files: &mut archive::Files,
        decoded: &mut BTreeMap<String, (usize, Arc<RgbaImage>)>,
        pkg_pixels: &mut u64,
        total_pixels: &mut u64,
        pixel_limit: u64,
        work: &mut Work,
    ) -> Result<PropSpec, String> {
        let image = fetch_image(
            &p.file,
            p.scale,
            ctx,
            files,
            decoded,
            pkg_pixels,
            total_pixels,
            pixel_limit,
            work,
        )
        .await?;
        let (physical_size, logical_size) = validate_prop_dimensions(&image, &p, ctx)?;
        Ok(PropSpec {
            image,
            scale: p.scale,
            columns: p.columns,
            rows: p.rows,
            physical_size,
            logical_size,
            offset: p.offset,
            shadow: p.shadow,
        })
    }

    let mut biomes = Vec::with_capacity(parsed.biomes.len());
    for b in parsed.biomes {
        let b_ctx = format!("biomes.{}", b.id.as_str());
        let mut terrain_layers = BTreeMap::new();
        for (role, layer) in b.terrain {
            let l_ctx = format!("{b_ctx}.terrain.{}", role.as_str());
            let image = fetch_image(
                &layer.file,
                layer.scale,
                &l_ctx,
                files,
                &mut decoded,
                &mut pkg_pixels,
                &mut total_pixels,
                pixel_limit,
                work,
            )
            .await?;
            validate_terrain_dimensions(&image, &layer, &l_ctx)?;
            terrain_layers.insert(
                role,
                TerrainLayer {
                    image,
                    mode: layer.mode,
                    scale: layer.scale,
                    emissive: layer.emissive,
                    shore_blend: layer.shore_blend,
                    face_shade: layer.face_shade,
                },
            );
        }

        let default_tree = match b.default_tree {
            Some(p) => Some(
                build_prop(
                    p,
                    &format!("{b_ctx}.props.default_tree"),
                    files,
                    &mut decoded,
                    &mut pkg_pixels,
                    &mut total_pixels,
                    pixel_limit,
                    work,
                )
                .await?,
            ),
            None => None,
        };
        let default_prop = match b.default_prop {
            Some(p) => Some(
                build_prop(
                    p,
                    &format!("{b_ctx}.props.default_prop"),
                    files,
                    &mut decoded,
                    &mut pkg_pixels,
                    &mut total_pixels,
                    pixel_limit,
                    work,
                )
                .await?,
            ),
            None => None,
        };
        let mut by_id = BTreeMap::new();
        for (id_key, p) in b.props_by_id {
            let spec = build_prop(
                p,
                &format!("{b_ctx}.props.by_id.{id_key}"),
                files,
                &mut decoded,
                &mut pkg_pixels,
                &mut total_pixels,
                pixel_limit,
                work,
            )
            .await?;
            by_id.insert(id_key, spec);
        }

        biomes.push(Arc::new(Biome {
            id: b.id,
            name: b.name,
            base_theater: b.base_theater,
            auto_apply_theaters: b.auto_apply_theaters,
            terrain: BiomeTerrain {
                layers: terrain_layers,
            },
            props: BiomeProps {
                default_tree,
                default_prop,
                by_id,
            },
            ambiance: b.ambiance,
            provider: ProviderId::Package(0),
        }));
    }

    Ok(TilesetLayer {
        biomes,
        map_bindings: parsed.map_bindings,
        generator_bindings: parsed.generator_bindings,
        unique_pixels: pkg_pixels,
    })
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn tilesets_manifest_strict_parsing_and_bindings_validation() {
        assert!(parse_manifest(b"[1]").is_err());
        assert!(parse_manifest(br#"{"schema":1,"biomes":[]}"#).is_err());

        // Duplicate case-folded map_bindings rejected.
        let dup_bind = br#"{"schema":1,"biomes":[{"id":"ash","name":"Ash"}],"map_bindings":{"Quartz":"ash","quartz":"ash"}}"#;
        assert!(parse_manifest(dup_bind).is_err());

        // Binding targeting undeclared biome slug rejected.
        let bad_target = json!({
            "schema": 1,
            "biomes": [{"id": "ash", "name": "Ash"}],
            "map_bindings": {"Quartz": "missing"}
        })
        .to_string();
        assert!(parse_manifest(bad_target.as_bytes()).is_err());

        // Seamless forbids columns/rows; sheet forbids tile_cells.
        for bad_terrain in [
            json!({"clear": {"file": "a.png", "mode": "seamless", "columns": 2}}),
            json!({"clear": {"file": "a.png", "mode": "sheet", "tile_cells": 2, "columns": 2, "rows": 2}}),
            json!({"clear": {"file": "a.png", "mode": "sheet", "columns": 2}}),
        ] {
            let doc = json!({
                "schema": 1,
                "biomes": [{"id": "ash", "name": "Ash", "terrain": bad_terrain}]
            })
            .to_string();
            assert!(parse_manifest(doc.as_bytes()).is_err(), "{doc}");
        }

        // Valid full manifest with terrain, props, ambiance, map_bindings, generator_bindings.
        let ok = json!({
            "schema": 1,
            "biomes": [{
                "id": "volcanic",
                "name": "Volcanic",
                "base_theater": "temperate",
                "auto_apply_theaters": ["temperate"],
                "terrain": {
                    "clear": {"file": "tiles/clear.png", "mode": "seamless", "tile_cells": 2, "scale": 2, "emissive": 0.25},
                    "water": {"file": "tiles/lava.png", "mode": "sheet", "columns": 2, "rows": 2, "shore_blend": 0.6}
                },
                "props": {
                    "default_tree": {"file": "tiles/tree.png", "columns": 2, "rows": 1, "offset": [0, -8]},
                    "by_id": {"TREE01": {"file": "tiles/tree.png"}}
                },
                "ambiance": {
                    "ambient_tint": [1.1, 0.9, 0.8],
                    "ambient_level": 1.0,
                    "ground_tint": [1.0, 0.95, 0.9],
                    "fog_color": [30, 12, 8],
                    "fog_strength": 0.4,
                    "palette_saturation": 1.15,
                    "minimap_colors": {"clear": [60, 50, 45], "water": [220, 80, 20]}
                }
            }],
            "map_bindings": {"Mod Quartz": "volcanic", "map-0123456789abcdef": "volcanic"},
            "generator_bindings": {"Switchyard": "volcanic"}
        })
        .to_string();
        let parsed = parse_manifest(ok.as_bytes()).unwrap();
        assert_eq!(parsed.biomes.len(), 1);
        assert_eq!(
            referenced_files(ok.as_bytes()).unwrap(),
            vec![
                "tiles/clear.png".to_owned(),
                "tiles/lava.png".to_owned(),
                "tiles/tree.png".to_owned(),
            ]
        );
    }

    #[test]
    fn merge_preserves_pre_dedup_provenance_and_resolves_5_step_precedence() {
        let mk_biome = |id: &str, name: &str, theaters: &[&str]| {
            Arc::new(Biome {
                id: BiomeSlug::parse(id).unwrap(),
                name: name.into(),
                base_theater: None,
                auto_apply_theaters: theaters.iter().map(|s| (*s).to_owned()).collect(),
                terrain: BiomeTerrain::default(),
                props: BiomeProps::default(),
                ambiance: BiomeAmbiance::default(),
                provider: ProviderId::Package(0),
            })
        };

        let layer_a = TilesetLayer {
            biomes: vec![mk_biome("ash", "Ash A", &["temperate"])],
            map_bindings: BTreeMap::from([
                ("mod quartz".into(), BiomeSlug::parse("ash").unwrap()),
                (
                    "map-0123456789abcdef".into(),
                    BiomeSlug::parse("ash").unwrap(),
                ),
            ]),
            generator_bindings: BTreeMap::from([(
                "switchyard".into(),
                BiomeSlug::parse("ash").unwrap(),
            )]),
            unique_pixels: 0,
        };
        // Layer B redefines `ash` WITHOUT `temperate` in `auto_apply_theaters`, and adds `frost`.
        let layer_b = TilesetLayer {
            biomes: vec![
                mk_biome("ash", "Ash B", &[]),
                mk_biome("frost", "Frost", &["snow"]),
            ],
            map_bindings: BTreeMap::from([(
                "map-0123456789abcdef".into(),
                BiomeSlug::parse("frost").unwrap(),
            )]),
            generator_bindings: BTreeMap::new(),
            unique_pixels: 0,
        };

        let merged = ModTilesets::merge(&[
            (ProviderId::Package(0), &layer_a),
            (ProviderId::Package(1), &layer_b),
        ])
        .unwrap();

        // Deduplicated `order` has `ash` replaced by layer B and moved to the end before `frost`.
        assert_eq!(merged.order.len(), 2);
        assert_eq!(merged.order[0].name, "Ash B");
        assert_eq!(merged.order[1].name, "Frost");

        // Pre-deduplication provenance records that layer A's auto_apply_theaters("temperate")
        // was superseded by ProviderId::Package(1).
        assert!(merged.declared_bindings.iter().any(|d| {
            d.declaring_provider == ProviderId::Package(0)
                && d.kind == BiomeBindingKind::AutoApplyTheater
                && d.key == "temperate"
                && d.superseded_by_provider == Some(ProviderId::Package(1))
        }));

        // Step 1: Explicit unknown biome emits warning and falls back to stock theater.
        let unknown = BiomeSlug::parse("nonexistent").unwrap();
        let (res, warn) = merged.resolve_biome(
            Some(&unknown),
            Some("Mod Quartz"),
            "map-0123456789abcdef",
            "snow",
            false,
            None,
        );
        assert!(res.is_none());
        assert!(warn.is_some());

        // Step 2: Label binding beats hash binding; declaring_provider (0) stays distinct from final_biome_provider (1)!
        let (res, warn) = merged.resolve_biome(
            None,
            Some("Mod Quartz"),
            "map-0123456789abcdef",
            "snow",
            false,
            Some(0),
        );
        assert!(warn.is_none());
        let (biome, trace) = res.unwrap();
        assert_eq!(biome.name, "Ash B");
        assert_eq!(trace.declaring_provider, Some(ProviderId::Package(0)));
        assert_eq!(trace.final_biome_provider, ProviderId::Package(1));
        assert_eq!(
            trace.binding_kind_and_key,
            (BiomeBindingKind::MapLabel, "mod quartz".into())
        );

        // Step 3: Hash binding wins when label is unmatched.
        let (res, _) = merged.resolve_biome(
            None,
            Some("Other Map"),
            "map-0123456789abcdef",
            "temperate",
            false,
            None,
        );
        let (biome, trace) = res.unwrap();
        assert_eq!(biome.id.as_str(), "frost");
        assert_eq!(trace.binding_kind_and_key.0, BiomeBindingKind::MapHash);

        // Ambiguous flag skips steps 2 & 3 and falls through to step 4 (`snow` -> `frost`).
        let (res, _) = merged.resolve_biome(
            None,
            Some("Mod Quartz"),
            "map-0123456789abcdef",
            "snow",
            true,
            None,
        );
        let (biome, trace) = res.unwrap();
        assert_eq!(biome.id.as_str(), "frost");
        assert_eq!(
            trace.binding_kind_and_key,
            (BiomeBindingKind::AutoApplyTheater, "snow".into())
        );

        // Step 5: Redefined `ash` no longer auto-applies to `temperate` -> stock theater!
        let (res, warn) =
            merged.resolve_biome(None, None, "map-ffffffffffffffff", "temperate", false, None);
        assert!(res.is_none() && warn.is_none());

        // Generator binding matches raw and "Mod "-prefixed names.
        assert_eq!(
            merged.generator_binding("Mod Switchyard"),
            Some(GeneratorBinding {
                key: "switchyard".into(),
                declaring_provider: ProviderId::Package(0),
                biome_id: BiomeSlug::parse("ash").unwrap(),
            })
        );
    }
}
