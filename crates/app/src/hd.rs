//! Presentation-only HD base-pack loader (`glasnost-hd.mix`).
//!
//! An optional flat MIX archive placed beside the game's `.mix` archives (never
//! added to the S-0005 search order, never seen by `glasnost-convert`,
//! `glasnost-sim`, saves, replays, or multiplayer hashes). Supplies scaled
//! indexed sprites (`.SHP`/theater objects), scaled terrain tiles (`.TMP`),
//! native scaled voxel density, and true-colour HD sidebar cameos (`.PNG`)
//! underneath any `glasnost-art` pack or enabled mod.

use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::sync::Arc;

use glasnost_fmt::mix::id_hash;
use glasnost_vfs::{ArchiveId, FileRef, Resolved, Vfs};
use image::{DynamicImage, ImageDecoder, ImageFormat, ImageReader, RgbaImage};
use serde::Deserialize;

/// Manifest entry inside [`glasnost_vfs::HD_ARCHIVE`].
pub const MANIFEST_NAME: &str = "HD.JSON";

const MAX_MANIFEST_BYTES: u64 = 64 * 1024;
const MAX_ICON_BYTES: u64 = 2 * 1024 * 1024;
const MAX_ICON_DIM: u32 = 512;

fn default_scale() -> u8 {
    1
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    version: u32,
    #[serde(default = "default_scale")]
    sprite_scale: u8,
    #[serde(default = "default_scale")]
    voxel_scale: u8,
    #[serde(default = "default_scale")]
    tile_scale: u8,
    #[serde(default = "default_scale")]
    icon_scale: u8,
}

impl Manifest {
    fn valid(self) -> Option<Self> {
        let ok = |s: u8| (1..=4).contains(&s);
        (self.version == 1
            && ok(self.sprite_scale)
            && ok(self.voxel_scale)
            && ok(self.tile_scale)
            && ok(self.icon_scale))
        .then_some(self)
    }
}

/// Loaded presentation-only HD assets for one map/theater.
#[derive(Clone, Debug)]
pub struct HdAssets {
    /// Integer texel density (`1..=4`) of indexed sprites in `files`.
    pub sprite_scale: u8,
    /// Maximum native voxel rasterisation density (`1..=4`).
    pub voxel_scale: u8,
    /// Integer texel density (`1..=4`) of terrain tiles in `files`.
    pub tile_scale: u8,
    files: BTreeMap<Vec<u8>, Vec<u8>>,
}

impl Default for HdAssets {
    fn default() -> Self {
        Self {
            sprite_scale: 1,
            voxel_scale: 1,
            tile_scale: 1,
            files: BTreeMap::new(),
        }
    }
}

impl HdAssets {
    /// Whether this pack supplies any higher-resolution (> 1×) battlefield art
    /// (scaled sprites, scaled terrain tiles, or scaled voxels).
    pub fn has_hd_map_art(&self) -> bool {
        self.voxel_scale > 1
            || ((self.sprite_scale > 1 || self.tile_scale > 1) && !self.files.is_empty())
    }

    /// A pack of 2x sprites `files` (upper-case names), for tests.
    #[cfg(test)]
    pub(crate) fn of_sprites(files: BTreeMap<Vec<u8>, Vec<u8>>) -> Self {
        Self {
            sprite_scale: 2,
            files,
            ..Self::default()
        }
    }

    /// Reads an HD asset by original filename (ASCII case-insensitive).
    pub fn get(&self, name: &[u8]) -> Option<&[u8]> {
        if self.files.is_empty() {
            return None;
        }
        let upper = name.to_ascii_uppercase();
        self.files.get(&upper).map(Vec::as_slice)
    }
}

fn find_archive(vfs: &Vfs) -> Option<ArchiveId> {
    let i = vfs
        .archives()
        .iter()
        .position(glasnost_vfs::Archive::is_hd)?;
    Some(ArchiveId(i as u32))
}

async fn read_manifest(vfs: &Vfs, archive: ArchiveId) -> Option<Manifest> {
    let entry = vfs.archive(archive)?.index.find(id_hash(MANIFEST_NAME))?;
    if u64::from(entry.size) > MAX_MANIFEST_BYTES {
        return None;
    }
    let bytes = vfs
        .read(&FileRef {
            archive,
            entry: *entry,
        })
        .await
        .ok()?;
    serde_json::from_slice::<Manifest>(&bytes)
        .ok()
        .and_then(Manifest::valid)
}

/// Loads the HD counterparts of `wanted` files (for the active map and theater
/// only) from `glasnost-hd.mix`, when present.
pub(crate) async fn load_map_assets(vfs: &Vfs, wanted: &BTreeSet<Vec<u8>>) -> HdAssets {
    let Some(archive) = find_archive(vfs) else {
        return HdAssets::default();
    };
    let Some(manifest) = read_manifest(vfs, archive).await else {
        return HdAssets::default();
    };
    let mut hd = HdAssets {
        sprite_scale: manifest.sprite_scale,
        voxel_scale: manifest.voxel_scale,
        tile_scale: manifest.tile_scale,
        files: BTreeMap::new(),
    };
    if hd.sprite_scale <= 1 && hd.tile_scale <= 1 {
        return hd;
    }
    let Some(arch) = vfs.archive(archive) else {
        return hd;
    };
    let mut names = Vec::new();
    let mut refs = Vec::new();
    for name in wanted {
        let Ok(text) = std::str::from_utf8(name) else {
            continue;
        };
        if let Some(entry) = arch.index.find(id_hash(text)) {
            names.push(name.to_ascii_uppercase());
            refs.push(Resolved::Member(FileRef {
                archive,
                entry: *entry,
            }));
        }
    }
    if refs.is_empty() {
        return hd;
    }
    for (name, result) in names.into_iter().zip(vfs.read_resolved_batch(&refs).await) {
        if let Ok(bytes) = result {
            hd.files.insert(name, bytes);
        }
    }
    hd
}

/// Decodes a bounded HD cameo PNG into RGBA.
fn decode_icon_png(bytes: &[u8]) -> Option<Arc<RgbaImage>> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_ICON_DIM);
    limits.max_image_height = Some(MAX_ICON_DIM);
    limits.max_alloc = Some(8 * 1024 * 1024);
    reader.limits(limits);
    let decoder = reader.into_decoder().ok()?;
    let (w, h) = decoder.dimensions();
    if w == 0 || h == 0 || w > MAX_ICON_DIM || h > MAX_ICON_DIM {
        return None;
    }
    let img = DynamicImage::from_decoder(decoder).ok()?;
    Some(Arc::new(img.into_rgba8()))
}

/// Reads HD RGBA sidebar icons from `glasnost-hd.mix` matching `requests`
/// (`(key, cameo_file_name)` where `cameo_file_name` is the 1× SHP name such as
/// `"MEYARDICON.SHP"` or bare stem `"MEYARDICON"`).
pub(crate) async fn load_icons<K: Ord>(
    vfs: &Vfs,
    requests: impl IntoIterator<Item = (K, String)>,
) -> (u8, BTreeMap<K, Arc<RgbaImage>>) {
    let mut out = BTreeMap::new();
    let Some(archive) = find_archive(vfs) else {
        return (1, out);
    };
    let Some(manifest) = read_manifest(vfs, archive).await else {
        return (1, out);
    };
    if manifest.icon_scale <= 1 {
        return (1, out);
    }
    let Some(arch) = vfs.archive(archive) else {
        return (1, out);
    };
    let mut keys = Vec::new();
    let mut refs = Vec::new();
    let mut seen_names: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    let mut unique_names: Vec<String> = Vec::new();
    for (key, raw_name) in requests {
        let stem = raw_name
            .rsplit_once('.')
            .map_or(raw_name.as_str(), |(s, _)| s);
        let png_name = format!("{}.PNG", stem.to_ascii_uppercase());
        if let Some(entry) = arch.index.find(id_hash(&png_name))
            && u64::from(entry.size) <= MAX_ICON_BYTES
        {
            let idx = keys.len();
            keys.push(Some(key));
            seen_names.entry(png_name.clone()).or_default().push(idx);
            if seen_names[&png_name].len() == 1 {
                unique_names.push(png_name);
                refs.push(Resolved::Member(FileRef {
                    archive,
                    entry: *entry,
                }));
            }
        }
    }
    if refs.is_empty() {
        return (manifest.icon_scale, out);
    }
    for (name, result) in unique_names
        .into_iter()
        .zip(vfs.read_resolved_batch(&refs).await)
    {
        if let Ok(bytes) = result
            && let Some(img) = decode_icon_png(&bytes)
            && let Some(indices) = seen_names.get(&name)
        {
            for &idx in indices {
                if let Some(key) = keys[idx].take() {
                    out.insert(key, img.clone());
                }
            }
        }
    }
    (manifest.icon_scale, out)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use std::rc::Rc;

    use glasnost_fmt::mix::{MixWriter, WriteLayout, id_hash};
    use glasnost_vfs::{GameOptions, HD_ARCHIVE, MemSource, PickedFile, Vfs};

    use super::*;

    fn make_png(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
        let img = image::RgbImage::from_pixel(w, h, image::Rgb(rgb));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    fn mount_hd(entries: Vec<(&str, Vec<u8>)>) -> Vfs {
        let mix = MixWriter {
            layout: WriteLayout::Plain,
            files: entries.into_iter().map(|(n, b)| (id_hash(n), b)).collect(),
        }
        .write();
        let mut vfs = Vfs::default();
        pollster::block_on(vfs.mount_install(vec![PickedFile {
            path: HD_ARCHIVE.into(),
            source: Rc::new(MemSource(mix)),
        }]));
        pollster::block_on(vfs.mount_startup(GameOptions::default()));
        vfs
    }

    #[test]
    fn loads_manifest_wanted_assets_and_hd_icons_without_entering_search_order() {
        let png = make_png(120, 96, [20, 140, 220]);
        let vfs = mount_hd(vec![
            (
                MANIFEST_NAME,
                br#"{"version":1,"sprite_scale":2,"voxel_scale":2,"tile_scale":2,"icon_scale":2}"#
                    .to_vec(),
            ),
            ("MEYARD.SHP", b"hd-yard".to_vec()),
            ("UNUSED.SHP", b"unused".to_vec()),
            ("MEYARDIC.PNG", png),
        ]);
        // Must never appear in the S-0005 simulation search order.
        assert!(vfs.search_order().is_empty());

        let wanted: BTreeSet<Vec<u8>> = [b"meyard.shp".to_vec()].into_iter().collect();
        let hd = pollster::block_on(load_map_assets(&vfs, &wanted));
        assert!(hd.has_hd_map_art());
        assert_eq!(hd.sprite_scale, 2);
        assert_eq!(hd.voxel_scale, 2);
        assert_eq!(hd.tile_scale, 2);
        assert_eq!(hd.get(b"MEYARD.SHP"), Some(&b"hd-yard"[..]));
        assert_eq!(hd.get(b"UNUSED.SHP"), None);

        let (icon_scale, icons) = pollster::block_on(load_icons(
            &vfs,
            vec![
                (0u32, "MEYARDIC.SHP".to_owned()),
                (1u32, "MISSING.SHP".to_owned()),
            ],
        ));
        assert_eq!(icon_scale, 2);
        assert_eq!(icons.len(), 1);
        assert_eq!(icons[&0].dimensions(), (120, 96));
    }

    #[test]
    fn invalid_manifest_disables_hd_pack_cleanly() {
        let vfs = mount_hd(vec![
            (
                MANIFEST_NAME,
                br#"{"version":99,"sprite_scale":2}"#.to_vec(),
            ),
            ("MEYARD.SHP", b"hd-yard".to_vec()),
        ]);
        let wanted: BTreeSet<Vec<u8>> = [b"MEYARD.SHP".to_vec()].into_iter().collect();
        let hd = pollster::block_on(load_map_assets(&vfs, &wanted));
        assert!(!hd.has_hd_map_art());
        assert_eq!(hd.get(b"MEYARD.SHP"), None);
    }
}
