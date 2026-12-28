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
const PACK_PIXELS: u64 = 16 * 1024 * 1024;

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

pub(crate) fn resource_name(name: &str) -> bool {
    valid_name(name)
        && (name.eq_ignore_ascii_case(MANIFEST)
            || matches!(
                extension(name).as_str(),
                "glb" | "gltf" | "bin" | "obj" | "mtl" | "png" | "webp" | "jpg" | "jpeg"
            ))
}

pub(super) struct Resources<'a> {
    vfs: &'a Vfs,
    files: BTreeMap<String, Option<Resolved>>,
    bytes: BTreeMap<String, Result<Arc<Vec<u8>>>>,
    images: BTreeMap<String, Result<Arc<RgbaImage>>>,
    pub(super) libraries: BTreeMap<String, Result<Arc<super::mesh::Library>>>,
    remaining: u64,
    pixels: u64,
    pub(super) triangles: usize,
}

impl<'a> Resources<'a> {
    pub(super) fn picked(vfs: &'a Vfs) -> Option<Self> {
        let mut files = BTreeMap::new();
        for f in vfs.loose_files() {
            let Some((dir, name)) = f.name.split_once('/') else {
                continue;
            };
            if !dir.eq_ignore_ascii_case(super::DIRECTORY) || !resource_name(name) {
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
        files.contains_key(MANIFEST).then_some(Self {
            vfs,
            files,
            bytes: BTreeMap::new(),
            images: BTreeMap::new(),
            libraries: BTreeMap::new(),
            remaining: INPUT_BYTES,
            pixels: PACK_PIXELS,
            triangles: 131_072,
        })
    }

    pub(super) async fn read(&mut self, name: &str) -> Result<Arc<Vec<u8>>> {
        if !valid_name(name) {
            return Err("expected a plain file name inside glasnost-art");
        }
        let key = name.to_ascii_lowercase();
        if let Some(result) = self.bytes.get(&key) {
            return result.clone();
        }
        let file = self
            .files
            .get(&key)
            .ok_or("file missing from the art folder")?
            .as_ref()
            .ok_or("ambiguous file names differing only in case")?;
        let limit = if key == MANIFEST {
            MANIFEST_BYTES
        } else {
            FILE_BYTES
        };
        if file.len() > limit {
            return Err("file exceeds the size limit");
        }
        self.remaining = self
            .remaining
            .checked_sub(file.len())
            .ok_or("pack input limit exceeded")?;
        let result = self
            .vfs
            .read_resolved(file)
            .await
            .map_err(|_| "file could not be read")
            .map(Arc::new);
        self.bytes.insert(key, result.clone());
        result
    }

    pub(super) async fn image(&mut self, name: &str) -> Result<Arc<RgbaImage>> {
        let key = name.to_ascii_lowercase();
        if let Some(r) = self.images.get(&key) {
            return r.clone();
        }
        let format = match extension(name).as_str() {
            "png" => ImageFormat::Png,
            "jpg" | "jpeg" => ImageFormat::Jpeg,
            "webp" => ImageFormat::WebP,
            _ => return Err("expected a PNG, JPEG or WebP image"),
        };
        let bytes = self.read(name).await?;
        let result = self.decode(&bytes, format);
        self.images.insert(key, result.clone());
        result
    }

    pub(super) fn decode(&mut self, bytes: &[u8], format: ImageFormat) -> Result<Arc<RgbaImage>> {
        if image::guess_format(bytes).ok() != Some(format) {
            return Err("image header does not match its format");
        }
        let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        let decoder = reader
            .into_decoder()
            .map_err(|_| "invalid or oversized image header")?;
        let (w, h) = decoder.dimensions();
        let pixels = u64::from(w) * u64::from(h);
        if !(1..=IMAGE_PIXELS).contains(&pixels) || w > 4096 || h > 4096 {
            return Err("image exceeds the pixel limit");
        }
        // Count attempted expansions as well, including corrupt streams.
        self.pixels = self
            .pixels
            .checked_sub(pixels)
            .ok_or("pack pixel limit exceeded")?;
        let img = DynamicImage::from_decoder(decoder).map_err(|_| "invalid image data")?;
        Ok(Arc::new(img.into_rgba8()))
    }
}
