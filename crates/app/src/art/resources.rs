//! A pack sees only the flat set of files picked inside its directory.
//! No archive search, OS path resolution, URI fetches or gameplay data.

use std::{collections::BTreeMap, io::Cursor, sync::Arc};

use glasnost_vfs::{Resolved, Vfs};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};

pub(super) type Result<T> = std::result::Result<T, &'static str>;
pub(crate) const MANIFEST: &str = "pack.json";
const MANIFEST_BYTES: u64 = 128 * 1024;
const FILE_BYTES: u64 = 8 * 1024 * 1024;
const INPUT_BYTES: u64 = 32 * 1024 * 1024;
const IMAGE_PIXELS: u64 = 4 * 1024 * 1024;
pub(super) const PACK_PIXELS: u64 = 16 * 1024 * 1024;
const HD_IMAGE_PIXELS: u64 = 16 * 1024 * 1024;
pub(super) const HD_PACK_PIXELS: u64 = 64 * 1024 * 1024;
pub(super) const PACK_TRIANGLES: usize = 131_072;
const HD_EFFECT_MAX_PIXELS: u64 = 16 * 1024 * 1024;

pub(crate) fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && !name.ends_with('.')
        && name.trim() == name
        && name
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"-_. ".contains(&c))
}

pub(super) fn extension(name: &str) -> String {
    name.rsplit_once('.')
        .map_or(String::new(), |(_, ext)| ext.to_ascii_lowercase())
}

pub(super) fn image_format(name: &str) -> Result<ImageFormat> {
    match extension(name).as_str() {
        "png" => Ok(ImageFormat::Png),
        "jpg" | "jpeg" => Ok(ImageFormat::Jpeg),
        "webp" => Ok(ImageFormat::WebP),
        _ => Err("expected a PNG, JPEG or WebP image"),
    }
}

pub(crate) fn resource_name(name: &str) -> bool {
    valid_name(name)
        && (name.eq_ignore_ascii_case(MANIFEST)
            || matches!(
                extension(name).as_str(),
                "glb" | "gltf" | "bin" | "obj" | "mtl" | "png" | "webp" | "jpg" | "jpeg"
            ))
}

/// A mod's entire art directory. Even an external model buffer or texture
/// must be a member of this snapshot.
pub struct Bundle {
    files: BTreeMap<String, Arc<Vec<u8>>>,
    animated: bool,
}

/// Ordered mod art bundles to layer from lowest to highest priority.
#[derive(Clone, Default)]
pub struct ArtLayers(Arc<[(String, Arc<Bundle>)]>);

impl ArtLayers {
    /// Create an ordered art layer stack from `(mod_name, bundle)` pairs.
    pub fn from_layers(layers: Vec<(String, Arc<Bundle>)>) -> Self {
        Self(layers.into())
    }

    /// Whether no packaged mod art layers are enabled.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Number of packaged mod art layers.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Ordered `(mod_name, bundle)` slice from lowest to highest priority.
    pub fn as_slice(&self) -> &[(String, Arc<Bundle>)] {
        &self.0
    }

    /// Last (highest-priority) layer, if any.
    pub fn last(&self) -> Option<&(String, Arc<Bundle>)> {
        self.0.last()
    }

    /// Name of the last (highest-priority) mod providing art, if any.
    pub fn last_provider(&self) -> Option<&str> {
        self.0.last().map(|(name, _)| name.as_str())
    }

    /// Comma-separated summary of all mods providing art, if any.
    pub fn provider_summary(&self) -> Option<String> {
        if self.0.is_empty() {
            return None;
        }
        Some(
            self.0
                .iter()
                .map(|(name, _)| name.as_str())
                .collect::<Vec<_>>()
                .join(", "),
        )
    }
}

impl Bundle {
    #[cfg(test)]
    pub(crate) fn new(
        files: impl Iterator<Item = (String, Vec<u8>)>,
    ) -> std::result::Result<Self, String> {
        Self::new_zip(files, true)
    }

    pub(crate) fn new_zip(
        files: impl Iterator<Item = (String, Vec<u8>)>,
        allow_animations: bool,
    ) -> std::result::Result<Self, String> {
        let mut remaining = INPUT_BYTES;
        let mut all = BTreeMap::new();
        for (name, data) in files.filter(|(n, _)| resource_name(n)) {
            let limit = if name == MANIFEST {
                MANIFEST_BYTES
            } else {
                FILE_BYTES
            };
            if data.len() as u64 > limit {
                return Err(format!(
                    "{name} exceeds the art file limit of {limit} bytes"
                ));
            }
            remaining = remaining
                .checked_sub(data.len() as u64)
                .ok_or("Art exceeds 32 MiB")?;
            all.insert(name, Arc::new(data));
        }
        let mut bundle = Self {
            files: all,
            animated: false,
        };
        bundle.animated = bundle.check_zip(allow_animations)?;
        Ok(bundle)
    }

    /// Declared model animations, recorded during ZIP validation for the UI.
    pub(crate) fn has_animations(&self) -> bool {
        self.animated
    }

    pub(super) fn get(&self, name: &str) -> Option<&Arc<Vec<u8>>> {
        self.files.get(&name.to_ascii_lowercase())
    }
}

#[derive(PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum ImageKey {
    File(String),
    // A validated view of a shared external glTF buffer. Include the
    // declared media type so a cache hit cannot bypass format checks.
    Range {
        file: String,
        offset: usize,
        length: usize,
        mime: &'static str,
    },
}

// The native authoring tool supplies bounded reads from the source folder.
// The ordinary mesh decoders drive these reads, including every sidecar.
#[cfg(not(target_arch = "wasm32"))]
type StagingRead<'a> = dyn FnMut(&str, u64) -> Result<Vec<u8>> + 'a;

/// Work already started is never refunded when an entry drops its geometry.
/// Each layer receives the remainder from all previous layers.
#[derive(Clone, Copy)]
pub(super) struct ModelWork {
    pub source_bytes: u64,
    pub static_triangles: usize,
    pub rig_triangles: usize,
    pub key_values: usize,
    pub rest_samples: usize,
    /// Load-time rest and sweep evaluations, independent of geometry storage.
    pub rig_evaluations: usize,
}

impl Default for ModelWork {
    fn default() -> Self {
        Self {
            // A primary file may need both the static and animated decoders.
            source_bytes: 2 * INPUT_BYTES,
            static_triangles: PACK_TRIANGLES,
            rig_triangles: super::MAX_RIG_EXPANDED_TRIS,
            key_values: super::MAX_EXPANDED_KEY_VALUES_PACK,
            rest_samples: 64_000_000,
            rig_evaluations: 8_000_000,
        }
    }
}

impl ModelWork {
    pub(super) fn charge_source(&mut self, bytes: usize) -> Result<()> {
        self.source_bytes = self
            .source_bytes
            .checked_sub(bytes as u64)
            .ok_or("model decode byte budget exceeded")?;
        Ok(())
    }

    pub(super) fn charge_rig(&mut self, triangles: usize, key_values: usize) -> Result<()> {
        let remaining_triangles = self
            .rig_triangles
            .checked_sub(triangles)
            .ok_or("rig triangle work budget exceeded")?;
        let remaining_keys = self
            .key_values
            .checked_sub(key_values)
            .ok_or("rig keyframe work budget exceeded")?;
        self.rig_triangles = remaining_triangles;
        self.key_values = remaining_keys;
        Ok(())
    }
}

pub(super) struct Resources<'a> {
    folder: Option<(&'a Vfs, BTreeMap<String, Option<Resolved>>)>,
    #[cfg(not(target_arch = "wasm32"))]
    staging: Option<&'a mut StagingRead<'a>>,
    bytes: BTreeMap<String, Result<Arc<Vec<u8>>>>,
    images: BTreeMap<ImageKey, Result<Arc<RgbaImage>>>,
    pub(super) libraries: BTreeMap<String, Result<Arc<super::mesh::Library>>>,
    remaining: u64,
    pixels: u64,
    max_image_pixels: u64,
    pub(super) triangles: usize,
    pub(super) model_work: ModelWork,
}

impl<'a> Resources<'a> {
    /// Per-image decoded pixel allowance for standalone effect sheets.
    /// Legacy (`scale == 1`) keeps the exact 1 Mi-pixel cap; HD effects
    /// (`scale > 1`) receive an explicit portable allowance up to `scale²` Mi-px.
    pub(super) fn effect_max_pixels(scale: u8) -> u64 {
        if scale <= 1 {
            1024 * 1024
        } else {
            (1024 * 1024 * u64::from(scale) * u64::from(scale)).min(HD_EFFECT_MAX_PIXELS)
        }
    }

    /// A ZIP may supply independent effect sheets beside its art pack. They
    /// stay decoded in the library, including while their row is disabled.
    pub(super) fn effect_png(bytes: &[u8], scale: u8) -> Result<Arc<RgbaImage>> {
        Self::effect_png_within(bytes, scale, Self::effect_max_pixels(scale))
    }

    /// Like [`Self::effect_png`], also enforcing `remaining` from the aggregate
    /// effect pixel budget before allocating decoded pixels.
    pub(super) fn effect_png_within(
        bytes: &[u8],
        scale: u8,
        remaining: u64,
    ) -> Result<Arc<RgbaImage>> {
        let mut reader = Self::empty();
        reader.pixels = remaining;
        reader.max_image_pixels = Self::effect_max_pixels(scale);
        reader.decode(bytes, ImageFormat::Png)
    }

    /// Configures this layer's pixel and triangle budgets from a shared pool
    /// across layered art packs.
    pub(super) fn with_budgets(mut self, pixels: u64, triangles: usize) -> Self {
        self.pixels = pixels;
        self.triangles = triangles;
        self
    }

    /// Returns the remaining `(decode_pixels, triangles)` after loading a layer.
    pub(super) fn remaining_budgets(&self) -> (u64, usize) {
        (self.pixels, self.triangles)
    }

    /// Unlocks portable `version: 2` per-image HD pixel limit without altering
    /// `version: 1`, and upgrades the shared decode pixel pool at most once
    /// across all layered art packs.
    pub(super) fn enable_v2_budgets(&mut self, upgraded: &mut bool) {
        if self.max_image_pixels < HD_IMAGE_PIXELS {
            self.max_image_pixels = HD_IMAGE_PIXELS;
        }
        if !*upgraded {
            self.pixels = self.pixels.saturating_add(HD_PACK_PIXELS - PACK_PIXELS);
            *upgraded = true;
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub(super) fn staging(read: &'a mut StagingRead<'a>) -> Self {
        Self {
            staging: Some(read),
            ..Self::empty()
        }
    }

    pub(super) fn bundled(bundle: &Bundle) -> Self {
        let mut resources = Self::empty();
        // All of these files have already been charged against the input
        // budget. There is deliberately no folder to fall back to.
        resources.bytes = bundle
            .files
            .iter()
            .map(|(k, v)| (k.clone(), Ok(v.clone())))
            .collect();
        resources
    }

    pub(super) fn picked(vfs: &'a Vfs) -> Option<Self> {
        // The browser can return every sibling directory on a case-sensitive
        // volume. Only the exact directory owning the manifest contributes
        // files, as on desktop. A second manifest makes the pack ambiguous.
        let mut manifests = vfs.loose_files().iter().filter_map(|f| {
            let (dir, name) = f.name.split_once('/')?;
            (dir.eq_ignore_ascii_case(super::DIRECTORY) && name.eq_ignore_ascii_case(MANIFEST))
                .then_some(dir)
        });
        let owner = manifests.next()?;
        let mut files = BTreeMap::new();
        for f in vfs.loose_files() {
            let Some((dir, name)) = f.name.split_once('/') else {
                continue;
            };
            if dir != owner || !resource_name(name) {
                continue;
            }
            // Never depend on OS or FileList enumeration order.
            files
                .entry(name.to_ascii_lowercase())
                .and_modify(|f| *f = None)
                .or_insert_with(|| {
                    Some(Resolved::Loose {
                        name: f.name.clone(),
                        source: f.source,
                        len: f.len,
                    })
                });
        }
        if manifests.next().is_some() {
            files.insert(MANIFEST.into(), None);
        }
        let mut resources = Self::empty();
        resources.folder = Some((vfs, files));
        Some(resources)
    }

    fn empty() -> Self {
        Self {
            folder: None,
            #[cfg(not(target_arch = "wasm32"))]
            staging: None,
            bytes: BTreeMap::new(),
            images: BTreeMap::new(),
            libraries: BTreeMap::new(),
            remaining: INPUT_BYTES,
            pixels: PACK_PIXELS,
            max_image_pixels: IMAGE_PIXELS,
            triangles: PACK_TRIANGLES,
            model_work: ModelWork::default(),
        }
    }

    pub(super) async fn read(&mut self, name: &str) -> Result<Arc<Vec<u8>>> {
        if !valid_name(name) {
            return Err("expected a plain file name inside glasnost-art");
        }
        let key = name.to_ascii_lowercase();
        if let Some(result) = self.bytes.get(&key) {
            return result.clone();
        }
        let limit = if key == MANIFEST {
            MANIFEST_BYTES
        } else {
            FILE_BYTES
        };
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(read) = &mut self.staging {
            let limit = limit.min(self.remaining);
            let data = Arc::new(read(name, limit)?);
            if data.len() as u64 > limit {
                return Err("file exceeds the size limit");
            }
            self.remaining -= data.len() as u64;
            self.bytes.insert(key, Ok(data.clone()));
            return Ok(data);
        }
        let (vfs, files) = self.folder.as_ref().ok_or("file missing from the mod")?;
        let file = files
            .get(&key)
            .ok_or("file missing from the art folder")?
            .as_ref()
            .ok_or("ambiguous file names differing only in case")?;
        if file.len() > limit {
            return Err("file exceeds the size limit");
        }
        self.remaining = self
            .remaining
            .checked_sub(file.len())
            .ok_or("pack input limit exceeded")?;
        let result = vfs
            .read_resolved(file)
            .await
            .map_err(|_| "file could not be read")
            .map(Arc::new);
        self.bytes.insert(key, result.clone());
        result
    }

    pub(super) async fn image(&mut self, name: &str) -> Result<Arc<RgbaImage>> {
        let format = image_format(name)?;
        let bytes = self.read(name).await?;
        self.cached_image(ImageKey::File(name.to_ascii_lowercase()), &bytes, format)
    }

    pub(super) fn cached_image(
        &mut self,
        key: ImageKey,
        bytes: &[u8],
        format: ImageFormat,
    ) -> Result<Arc<RgbaImage>> {
        if let Some(r) = self.images.get(&key) {
            return r.clone();
        }
        let result = self.decode(bytes, format);
        self.images.insert(key, result.clone());
        result
    }

    pub(super) fn decode(&mut self, bytes: &[u8], format: ImageFormat) -> Result<Arc<RgbaImage>> {
        decode_image_with_budget(
            bytes,
            format,
            self.max_image_pixels,
            4096,
            Some(&mut self.pixels),
        )
    }
}

/// Validates image header format and dimensions BEFORE full decode, optionally
/// charging a shared pixel budget against attempted expansions.
fn decode_image_with_budget(
    bytes: &[u8],
    format: ImageFormat,
    max_pixels: u64,
    max_side: u32,
    budget: Option<&mut u64>,
) -> Result<Arc<RgbaImage>> {
    if image::guess_format(bytes).ok() != Some(format) {
        return Err("image header does not match its format");
    }
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(max_side);
    limits.max_image_height = Some(max_side);
    limits.max_alloc = Some(if max_pixels > IMAGE_PIXELS {
        128 * 1024 * 1024
    } else {
        64 * 1024 * 1024
    });
    reader.limits(limits);
    let decoder = reader
        .into_decoder()
        .map_err(|_| "invalid or oversized image header")?;
    let (w, h) = decoder.dimensions();
    let pixels = u64::from(w) * u64::from(h);
    if !(1..=max_pixels).contains(&pixels) || w > max_side || h > max_side {
        return Err("image exceeds the pixel limit");
    }
    // Count attempted expansions as well, including corrupt streams.
    if let Some(remaining) = budget {
        *remaining = remaining
            .checked_sub(pixels)
            .ok_or("pack pixel limit exceeded")?;
    }
    let img = DynamicImage::from_decoder(decoder).map_err(|_| "invalid image data")?;
    Ok(Arc::new(img.into_rgba8()))
}

/// Shared crate-visible mod image decoder checking format and header dimensions
/// BEFORE full pixel expansion.
pub(crate) fn decode_mod_image(
    bytes: &[u8],
    format: ImageFormat,
    max_pixels: u64,
    max_side: u32,
) -> Result<Arc<RgbaImage>> {
    decode_image_with_budget(bytes, format, max_pixels, max_side, None)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn input_and_pixel_budgets_charge_once_without_evicting_earlier_files() {
    use super::tests::{picked, png};
    use pollster::block_on;

    let vfs = picked(vec![
        ("a.bin", vec![7; 4]),
        ("b.bin", vec![8; 2]),
        ("c.bin", vec![9]),
        ("a.png", png(2, 2, [1; 4])),
        ("b.png", png(2, 1, [2; 4])),
        ("c.png", png(1, 1, [3; 4])),
    ]);
    let mut files = Resources::picked(&vfs).unwrap();
    files.remaining = 5;
    let first = block_on(files.read("a.bin")).unwrap();
    assert!(
        block_on(files.read("b.bin"))
            .unwrap_err()
            .contains("input limit")
    );
    assert!(block_on(files.read("c.bin")).is_ok());
    assert_eq!(files.remaining, 0);
    assert!(Arc::ptr_eq(&first, &block_on(files.read("A.BIN")).unwrap()));

    let mut files = Resources::picked(&vfs).unwrap();
    files.pixels = 5;
    let first = block_on(files.image("a.png")).unwrap();
    assert!(
        block_on(files.image("b.png"))
            .unwrap_err()
            .contains("pack pixel limit")
    );
    assert!(block_on(files.image("c.png")).is_ok());
    assert_eq!(files.pixels, 0);
    assert!(Arc::ptr_eq(
        &first,
        &block_on(files.image("A.PNG")).unwrap()
    ));
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn embedded_texture_aliases_share_a_decode_only_inside_their_document() {
    use super::{
        mesh,
        tests::{glb, picked, png, triangle},
    };
    use pollster::block_on;
    use serde_json::json;

    let (mut doc, mut data) = triangle(4);
    let image = png(2, 2, [128; 4]);
    let view = json!({"buffer":0, "byteOffset":data.len(), "byteLength":image.len()});
    doc["bufferViews"]
        .as_array_mut()
        .unwrap()
        .extend([view.clone(), view]);
    data.extend(image);
    doc["buffers"][0]["byteLength"] = json!(data.len());
    doc["images"] =
        json!([{"bufferView":2, "mimeType":"image/png"},{"bufferView":3, "mimeType":"image/png"}]);
    doc["textures"] = json!([{"source":0},{"source":1}]);
    doc["materials"] = json!([{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}},
        {"pbrMetallicRoughness":{"baseColorTexture":{"index":1}}}]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let binary = glb(doc.clone(), data.clone());
    doc["images"][1]["mimeType"] = json!("image/jpeg");
    let vfs = picked(vec![
        ("one.glb", binary.clone()),
        ("two.glb", binary),
        ("wrong.glb", glb(doc, data)),
    ]);
    let mut files = Resources::picked(&vfs).unwrap();
    files.pixels = 8;
    for (name, left) in [("one.glb", 4), ("two.glb", 0)] {
        block_on(mesh::load(&mut files, name)).unwrap();
        assert_eq!(files.pixels, left);
    }
    files.pixels = 8;
    assert!(block_on(mesh::load(&mut files, "wrong.glb")).is_err());
}

#[cfg(all(test, not(target_arch = "wasm32")))]
#[test]
fn shared_binary_textures_charge_one_decode_per_range() {
    use super::{
        mesh,
        tests::{picked, png, triangle},
    };
    use pollster::block_on;
    use serde_json::json;

    let (mut doc, mut data) = triangle(4);
    let image = png(2, 2, [128; 4]);
    let offset = data.len();
    doc["bufferViews"]
        .as_array_mut()
        .unwrap()
        .push(json!({"buffer":0, "byteOffset":offset, "byteLength":image.len()}));
    data.extend_from_slice(&image);
    doc["buffers"][0]["byteLength"] = json!(data.len());
    doc["images"] = json!([{"bufferView":2, "mimeType":"image/png"}]);
    doc["textures"] = json!([{"source":0}]);
    doc["materials"] = json!([{"pbrMetallicRoughness":{"baseColorTexture":{"index":0}}}]);
    doc["meshes"][0]["primitives"][0]["material"] = json!(0);
    let mut entries = vec![
        ("local.bin", data),
        ("one.gltf", doc.to_string().into_bytes()),
    ];
    doc["buffers"][0]["uri"] = json!("local.bin");
    entries.push(("two.gltf", doc.to_string().into_bytes()));
    doc["images"][0]["mimeType"] = json!("image/jpeg");
    entries.push(("wrong.gltf", doc.to_string().into_bytes()));
    doc["images"][0]["mimeType"] = json!("image/png");
    doc["bufferViews"][2]["byteOffset"] = json!(offset - 4);
    entries.push(("shifted.gltf", doc.to_string().into_bytes()));
    let vfs = picked(entries);
    let mut files = Resources::picked(&vfs).unwrap();
    files.pixels = 4;
    for name in ["one.gltf", "two.gltf"] {
        block_on(mesh::load(&mut files, name)).unwrap();
        assert_eq!(files.pixels, 0);
    }
    for name in ["wrong.gltf", "shifted.gltf"] {
        assert!(block_on(mesh::load(&mut files, name)).is_err());
    }
}
