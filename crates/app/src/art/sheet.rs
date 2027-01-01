//! Optional colour frames. Legacy SHP metadata remains authoritative for
//! animation, frame numbering and shadow/depth data (S-0102, S-0107, S-0108).

use std::{collections::BTreeMap, sync::Arc};

use glasnost_render::scene::Scene;
use image::RgbaImage;
use serde::Deserialize;

use super::resources::{Resources, Result};

fn default_scale() -> u8 {
    1
}

/// A one-shot animation has its own frame range and no SHP or team colours.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct EffectGrid {
    pub file: String,
    columns: u32,
    rows: u32,
    #[serde(default)]
    offset: [i32; 2],
    #[serde(default = "default_scale")]
    scale: u8,
}

impl EffectGrid {
    pub(crate) const MAX_BYTES: usize = 4 * 1024 * 1024;
    pub(crate) const HD_MAX_BYTES: usize = 16 * 1024 * 1024;

    pub(crate) fn new(file: String, columns: u32, rows: u32, offset: [i32; 2], scale: u8) -> Self {
        Self {
            file,
            columns,
            rows,
            offset,
            scale,
        }
    }

    pub(crate) fn max_bytes(&self) -> Result<usize> {
        match self.scale {
            1 => Ok(Self::MAX_BYTES),
            2..=4 => Ok(Self::HD_MAX_BYTES),
            _ => Err("scale must be between 1 and 4"),
        }
    }

    fn validate_meta(&self, byte_len: usize) -> Result<usize> {
        let count = u64::from(self.columns) * u64::from(self.rows);
        if !(1..=64).contains(&count) || self.offset.iter().any(|v| v.unsigned_abs() > 512) {
            return Err("use 1-64 effect frames and offsets within 512 pixels");
        }
        let max_bytes = self.max_bytes()?;
        if byte_len > max_bytes {
            return Err(if self.scale == 1 {
                "effect PNG exceeds 4 MiB"
            } else {
                "HD effect PNG exceeds 16 MiB"
            });
        }
        Ok(count as usize)
    }

    fn build_sheet(self, image: Arc<RgbaImage>, count: usize) -> Result<Sheet> {
        let (physical_size, logical_size) =
            frame_size(&image, self.columns, self.rows, self.scale)?;
        Ok(Sheet {
            id: 0, // A separate frame cache for this one effect.
            layer: None,
            entry: 1,
            image,
            columns: self.columns,
            start: 0,
            end: count,
            repeat: false,
            physical_size,
            logical_size,
            scale: self.scale,
            offset: (self.offset[0], self.offset[1]),
            team: None,
        })
    }

    pub(crate) fn decode(self, bytes: &[u8]) -> Result<Sheet> {
        let count = self.validate_meta(bytes.len())?;
        let image = Resources::effect_png(bytes, self.scale)?;
        self.build_sheet(image, count)
    }

    /// Decode an effect PNG while enforcing `remaining_pixels` from the
    /// aggregate effect pixel budget before allocating decoded pixels.
    pub(crate) fn decode_within(self, bytes: &[u8], remaining_pixels: u64) -> Result<Sheet> {
        let count = self.validate_meta(bytes.len())?;
        let image = Resources::effect_png_within(bytes, self.scale, remaining_pixels).map_err(
            |e| match e {
                "pack pixel limit exceeded" => "combined effect sheets exceed 16M pixel budget",
                other => other,
            },
        )?;
        self.build_sheet(image, count)
    }

    /// Reuse an already-decoded `Arc<RgbaImage>` from the same archive entry,
    /// still enforcing this entry's byte cap, per-scale pixel cap, and grid
    /// divisibility.
    pub(crate) fn with_decoded(self, image: Arc<RgbaImage>, byte_len: usize) -> Result<Sheet> {
        let count = self.validate_meta(byte_len)?;
        let (w, h) = image.dimensions();
        let pixels = u64::from(w) * u64::from(h);
        if !(1..=Resources::effect_max_pixels(self.scale)).contains(&pixels) || w > 4096 || h > 4096
        {
            return Err("image exceeds the pixel limit");
        }
        self.build_sheet(image, count)
    }
}

/// Validates grid divisibility, per-cell scale divisibility, logical 512 px
/// cap, and physical 2048 px cap. Shared across staging, runtime installation,
/// and standalone effect decoding.
pub(super) fn frame_size(
    image: &RgbaImage,
    columns: u32,
    rows: u32,
    scale: u8,
) -> Result<((u32, u32), (i32, i32))> {
    if !(1..=4).contains(&scale) {
        return Err("scale must be between 1 and 4");
    }
    let (w, h) = image.dimensions();
    if !w.is_multiple_of(columns) || !h.is_multiple_of(rows) {
        return Err("grid must divide image dimensions exactly");
    }
    let (cw, ch) = (w / columns, h / rows);
    let s = u32::from(scale);
    if !cw.is_multiple_of(s) || !ch.is_multiple_of(s) {
        return Err("cell dimensions must be divisible by scale");
    }
    let (lw, lh) = (cw / s, ch / s);
    if lw == 0 || lh == 0 || lw > 512 || lh > 512 {
        return Err("sprite frame or offset exceeds 512 pixels");
    }
    if cw > 2048 || ch > 2048 {
        return Err("HD sprite frame exceeds 2048 pixels");
    }
    Ok(((cw, ch), (lw as i32, lh as i32)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Grid {
    pub sprite: String,
    pub file: String,
    columns: Option<u32>,
    rows: Option<u32>,
    first: Option<usize>,
    #[serde(default)]
    offset: [i32; 2],
    team_color: Option<[u8; 3]>,
    #[serde(default, deserialize_with = "super::present")]
    pub scale: Option<u8>,
}

impl Grid {
    /// Resolved integer scale for `version` (`version: 1` rejects `"scale"`).
    pub(super) fn validated_scale(&self, version: u32) -> Result<u8> {
        match (version, self.scale) {
            (1, Some(_)) => Err("scale requires pack version 2"),
            (_, None) => Ok(1),
            (_, Some(s)) if (1..=4).contains(&s) => Ok(s),
            _ => Err("scale must be between 1 and 4"),
        }
    }

    /// The frame grid can be checked without knowing the target SHP.
    #[allow(clippy::type_complexity)]
    pub(super) fn cell_size(
        &self,
        image: &RgbaImage,
        version: u32,
    ) -> Result<((u32, u32), (i32, i32), u8)> {
        let (columns, rows) = self.dimensions(version)?;
        let scale = self.validated_scale(version)?;
        let (phys, logical) = frame_size(image, columns, rows, scale)?;
        Ok((phys, logical, scale))
    }

    /// Validate what we know before opening the image or the target SHP.
    pub(super) fn dimensions(&self, version: u32) -> Result<(u32, u32)> {
        let _ = self.validated_scale(version)?;
        let (columns, rows) = (self.columns.unwrap_or(1), self.rows.unwrap_or(1));
        if columns == 0 || rows == 0 {
            return Err("grid must have positive columns and rows");
        }
        if self.offset.iter().any(|v| v.unsigned_abs() > 512) {
            return Err("sprite frame or offset exceeds 512 pixels");
        }
        // The SHP header stores a 16-bit frame count.
        let cells = u64::from(columns) * u64::from(rows);
        if cells > 1024 || self.first.unwrap_or(0) > u16::MAX as usize - cells as usize {
            return Err("invalid sheet frame range");
        }
        Ok((columns, rows))
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Sheet {
    pub(crate) id: usize,
    /// Optional layer name for multi-layer runtime diagnostics (`None` for single/loose pack).
    pub(crate) layer: Option<Arc<str>>,
    /// 1-based entry index within this layer's `pack.json` for diagnostics.
    pub(crate) entry: usize,
    image: Arc<RgbaImage>,
    columns: u32,
    start: usize,
    end: usize,
    repeat: bool,
    /// Physical texel dimensions of one cell (used for cropping & Scene upload).
    pub(crate) physical_size: (u32, u32),
    /// Logical 1× map pixel dimensions of one cell (used for placement & culling).
    pub(crate) logical_size: (i32, i32),
    /// Integer texel density (`1..=4`).
    pub(crate) scale: u8,
    pub(crate) offset: (i32, i32),
    team: Option<[u8; 3]>,
}

impl Sheet {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn new(
        id: usize,
        layer: Option<Arc<str>>,
        entry: usize,
        image: Arc<RgbaImage>,
        frames: usize,
        grid: Grid,
        version: u32,
        remaining: &mut u64,
    ) -> Result<Self> {
        let (w, h) = image.dimensions();
        let (columns, rows) = grid.dimensions(version)?;
        let (physical_size, logical_size, scale) = grid.cell_size(&image, version)?;
        let cells = (columns * rows) as usize;
        let repeat = cells == 1 && grid.first.is_none();
        let start = grid.first.unwrap_or(0);
        if start >= frames || cells > frames - start {
            return Err("invalid sheet frame range");
        }
        *remaining = remaining
            .checked_sub(u64::from(w) * u64::from(h))
            .ok_or("sheet pixel limit exceeded")?;
        Ok(Self {
            id,
            layer,
            entry,
            image,
            columns,
            start,
            end: if repeat { frames } else { start + cells },
            repeat,
            physical_size,
            logical_size,
            scale,
            offset: (grid.offset[0], grid.offset[1]),
            team: grid.team_color,
        })
    }

    #[cfg(test)]
    pub(super) fn for_test(id: usize, layer: Option<&str>, entry: usize) -> Self {
        Self {
            id,
            layer: layer.map(Arc::<str>::from),
            entry,
            image: Arc::new(RgbaImage::new(1, 1)),
            columns: 1,
            start: 0,
            end: 1,
            repeat: true,
            physical_size: (1, 1),
            logical_size: (1, 1),
            scale: 1,
            offset: (0, 0),
            team: None,
        }
    }

    pub(crate) fn set_id(&mut self, id: usize) {
        self.id = id;
    }

    pub(crate) fn is_hd(&self) -> bool {
        self.scale > 1
    }

    pub(crate) fn image(&self) -> &Arc<RgbaImage> {
        &self.image
    }

    pub(crate) fn image_ptr(&self) -> usize {
        Arc::as_ptr(&self.image) as usize
    }

    pub(crate) fn image_pixels(&self) -> u64 {
        let (w, h) = self.image.dimensions();
        u64::from(w).saturating_mul(u64::from(h))
    }

    pub(crate) fn cell(&self, frame: usize) -> Option<u32> {
        (self.start..self.end).contains(&frame).then(|| {
            if self.repeat {
                0
            } else {
                (frame - self.start) as u32
            }
        })
    }
}

/// Scene IDs are local to the painter and shared by all instances.
#[derive(Default)]
pub(crate) struct Frames(BTreeMap<(usize, u32), u32>);

impl Frames {
    pub(crate) fn get(&mut self, scene: &mut Scene, sheet: &Sheet, cell: u32) -> u32 {
        *self.0.entry((sheet.id, cell)).or_insert_with(|| {
            let (w, h) = sheet.physical_size;
            let pixels = image::imageops::crop_imm(
                &*sheet.image,
                cell % sheet.columns * w,
                cell / sheet.columns * h,
                w,
                h,
            )
            .to_image()
            .into_raw();
            // The middle of the house ramp (S-0103) only for an explicitly keyed colour.
            let indices = sheet.team.map(|team| {
                pixels
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| if p[..3] == team { 23 } else { 0 })
                    .collect::<Vec<_>>()
            });
            scene
                .add_rgba_scaled(w, h, sheet.scale, pixels, indices.as_deref())
                .expect("validated sheet cell")
        })
    }
}
