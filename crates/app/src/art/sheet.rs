//! Optional colour frames. Legacy SHP metadata remains authoritative for
//! animation, frame numbering and shadow/depth data (S-0102, S-0107, S-0108).

use std::{
    collections::{BTreeMap, HashSet},
    sync::Arc,
};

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
        let max_pixels = Resources::effect_max_pixels(self.scale);
        self.with_decoded_limits(image, byte_len, max_pixels, 4096)
    }

    /// Install an already decoded grid under its source format's image limits.
    /// VFX textures have a separate allowance even at scale 1.
    pub(crate) fn with_decoded_limits(
        self,
        image: Arc<RgbaImage>,
        byte_len: usize,
        max_pixels: u64,
        max_side: u32,
    ) -> Result<Sheet> {
        let count = self.validate_meta(byte_len)?;
        let (w, h) = image.dimensions();
        let pixels = u64::from(w) * u64::from(h);
        if !(1..=max_pixels).contains(&pixels) || w > max_side || h > max_side {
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

    pub(crate) fn cell_origin(&self, cell: u32) -> (u32, u32) {
        let (w, h) = self.physical_size;
        (cell % self.columns * w, cell / self.columns * h)
    }

    /// Whether `cell` has any non-transparent pixel at its native physical density.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn cell_has_coverage(&self, cell: u32) -> bool {
        let (lw, lh) = (self.logical_size.0 as u32, self.logical_size.1 as u32);
        self.cell_has_coverage_in_rect(cell, self.scale, (0, 0, lw, lh))
    }

    /// Whether `cell`, sampled at integer density `density` (`1..=self.scale`)
    /// using the exact compositor center-sampling grid (`compose.rs` / `map_gpu.wgsl`),
    /// has any pixel with `alpha > 0` inside logical rect `[x0..x1, y0..y1]`
    /// (clamped to `logical_size`). Supports Round 16 F01 & F08 cleanly without
    /// exposing private `Sheet` fields.
    pub(crate) fn cell_has_coverage_in_rect(
        &self,
        cell: u32,
        density: u8,
        local_rect: (u32, u32, u32, u32),
    ) -> bool {
        let (lw, lh) = (self.logical_size.0 as u32, self.logical_size.1 as u32);
        let x0 = local_rect.0.min(lw);
        let y0 = local_rect.1.min(lh);
        let x1 = local_rect.2.min(lw);
        let y1 = local_rect.3.min(lh);
        if x1 <= x0 || y1 <= y0 {
            return false;
        }
        let d = u32::from(density.clamp(1, self.scale));
        let (pw, ph) = self.physical_size;
        let (tw, th) = (lw * d, lh * d);
        let (ox, oy) = self.cell_origin(cell);
        let (img_w, img_h) = self.image.dimensions();
        if ox + pw > img_w || oy + ph > img_h {
            return false;
        }
        let native = d == u32::from(self.scale);
        for dy in (y0 * d)..(y1 * d) {
            let sy = if native {
                dy
            } else {
                (((2 * u64::from(dy) + 1) * u64::from(ph)) / (2 * u64::from(th))) as u32
            };
            for dx in (x0 * d)..(x1 * d) {
                let sx = if native {
                    dx
                } else {
                    (((2 * u64::from(dx) + 1) * u64::from(pw)) / (2 * u64::from(tw))) as u32
                };
                if self.image.get_pixel(ox + sx, oy + sy)[3] != 0 {
                    return true;
                }
            }
        }
        false
    }
}

#[cfg(target_arch = "wasm32")]
pub(crate) const DEFAULT_FRAMES_CPU_CAP: usize = 32 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const DEFAULT_FRAMES_CPU_CAP: usize = 64 * 1024 * 1024;

/// Result of an in-place tier downgrade across retained `Frames` slots.
#[derive(Debug, Default)]
pub(crate) struct DowngradeReport {
    /// Retained references to old HD `FrameId`s that must be remapped to
    /// either an already-resident `1×` slot or the lazy `1×1` transparent fallback.
    pub(crate) duplicate_remap: BTreeMap<u32, u32>,
    /// Redundant old HD slots to release AFTER callers apply `duplicate_remap`
    /// across retained item lists.
    pub(crate) redundant_hd_ids: Vec<u32>,
    /// Number of HD slots rewritten in place at the target density.
    pub(crate) downgraded_in_place: usize,
    /// Number of HD slots that fell back to `fallback_1x1_id` under zero headroom.
    pub(crate) fallback_count: usize,
}

/// Density-keyed scene image cache for sprite sheets, local to the painter and
/// shared across instances. Enforces a bounded CPU pixel cap and supports
/// zero-excess in-place tier downgrades, lazy `1×1` fallback (F04), and Tier 2
/// unused optional sheet eviction (F03).
pub(crate) struct Frames {
    /// `(sheet_id, cell, density) -> scene_image_id`
    entries: BTreeMap<(usize, u32, u8), u32>,
    /// Charged pixel storage (`5 * w * h` bytes) per managed scene slot.
    slot_bytes: BTreeMap<u32, usize>,
    cpu_bytes: usize,
    cpu_cap: usize,
    /// Minimum headroom promised to offscreen deploy frames until playback
    /// draws the full animation list later in the same redraw. No pixel buffers.
    deferred: BTreeMap<(usize, u32), usize>,
    deferred_bytes: usize,
    free_slots: Vec<u32>,
    /// Lazily allocated `1×1` transparent fallback slot (Round 16 F04: stays
    /// `None` until first actual fallback use so indexed-only scenes keep the
    /// dummy RGBA path and full cold `2 × 4096²` indexed capacity!).
    fallback_1x1_id: Option<u32>,
    /// Pre-reserved 5-byte pixel buffers kept outside the atlas-visible `Scene`
    /// so activating `fallback_1x1_id` requires zero new pixel heap allocations.
    reserved_fallback_rgba: Option<Vec<u8>>,
    reserved_fallback_idx: Option<Vec<u8>>,
    /// One representative diagnostic if zero-headroom fallback was triggered.
    pub(crate) warning: Option<String>,
}

impl Default for Frames {
    fn default() -> Self {
        Self::with_cap(DEFAULT_FRAMES_CPU_CAP)
    }
}

fn crop_cell_at_density(
    sheet: &Sheet,
    cell: u32,
    density: u8,
) -> (u32, u32, Vec<u8>, Option<Vec<u8>>) {
    let d = density.clamp(1, sheet.scale);
    let (pw, ph) = sheet.physical_size;
    let (lw, lh) = (sheet.logical_size.0 as u32, sheet.logical_size.1 as u32);
    let (tw, th) = (lw * u32::from(d), lh * u32::from(d));
    let (ox, oy) = sheet.cell_origin(cell);
    let pixels = if d == sheet.scale {
        image::imageops::crop_imm(&*sheet.image, ox, oy, pw, ph)
            .to_image()
            .into_raw()
    } else {
        let mut buf = Vec::with_capacity((tw as usize) * (th as usize) * 4);
        for dy in 0..th {
            let sy = (((2 * u64::from(dy) + 1) * u64::from(ph)) / (2 * u64::from(th))) as u32;
            for dx in 0..tw {
                let sx = (((2 * u64::from(dx) + 1) * u64::from(pw)) / (2 * u64::from(tw))) as u32;
                buf.extend_from_slice(&sheet.image.get_pixel(ox + sx, oy + sy).0);
            }
        }
        buf
    };
    // The middle of the house ramp (S-0103) only for an explicitly keyed colour.
    // Owned `Vec<u8>` is swapped in place with alpha by `Scene::put_rgba_scaled_owned`
    // for exact `5N` total pixel bytes (never `6N`!).
    let indices = sheet.team.map(|team| {
        pixels
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| if p[..3] == team { 23 } else { 0 })
            .collect::<Vec<_>>()
    });
    (tw, th, pixels, indices)
}

impl Frames {
    pub(crate) fn with_cap(cpu_cap: usize) -> Self {
        Self {
            entries: BTreeMap::new(),
            slot_bytes: BTreeMap::new(),
            cpu_bytes: 0,
            cpu_cap,
            deferred: BTreeMap::new(),
            deferred_bytes: 0,
            free_slots: Vec::new(),
            fallback_1x1_id: None,
            reserved_fallback_rgba: Some(vec![0u8; 4]),
            reserved_fallback_idx: Some(vec![0u8; 1]),
            warning: None,
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn len(&self) -> usize {
        self.entries.len()
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn cpu_bytes(&self) -> usize {
        self.cpu_bytes
    }

    /// Adjusts the CPU pixel storage cap (used by tests to exercise lowered-cap
    /// zero-headroom downgrade fallback per Round 16 F09).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn set_cpu_cap(&mut self, cap: usize) {
        self.cpu_cap = cap;
    }

    /// Returns the lazily installed `1×1` fallback scene ID if it has been activated.
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn fallback_1x1_id(&self) -> Option<u32> {
        self.fallback_1x1_id
    }

    /// Lazily installs the `1×1` transparent fallback slot ONLY on first actual
    /// fallback use (Round 16 F04), consuming pre-reserved pixel buffers.
    pub(crate) fn ensure_fallback_1x1(&mut self, scene: &mut Scene) -> u32 {
        if let Some(id) = self.fallback_1x1_id {
            return id;
        }
        let rgba = self
            .reserved_fallback_rgba
            .take()
            .unwrap_or_else(|| vec![0u8; 4]);
        let idx = self
            .reserved_fallback_idx
            .take()
            .unwrap_or_else(|| vec![0u8; 1]);
        let id = scene
            .put_rgba_scaled_owned(None, 1, 1, 1, rgba, Some(idx))
            .expect("1x1 fallback slot");
        self.fallback_1x1_id = Some(id);
        id
    }

    fn upload_bytes(&self, sheet: &Sheet, density: u8) -> Option<usize> {
        let tw = (sheet.logical_size.0 as usize).checked_mul(usize::from(density))?;
        let th = (sheet.logical_size.1 as usize).checked_mul(usize::from(density))?;
        let bytes = tw.checked_mul(th)?.checked_mul(5)?;
        let used = self.cpu_bytes.checked_add(self.deferred_bytes)?;
        (used.checked_add(bytes)? <= self.cpu_cap).then_some(bytes)
    }

    /// Select the same source as `try_get_sprite` without cropping a culled cell.
    /// Any permitted resident density suffices even with no upload headroom.
    fn sprite_min_bytes(&self, sheet: &Sheet, cell: u32, max_density: u8) -> Option<usize> {
        if self.deferred.contains_key(&(sheet.id, cell))
            || (1..=sheet.scale.min(max_density.clamp(1, 4)))
                .any(|d| self.entries.contains_key(&(sheet.id, cell, d)))
        {
            Some(0)
        } else {
            self.upload_bytes(sheet, 1)
        }
    }

    /// An intervening upload must not turn a culled replacement into a
    /// visible SHP after the deploy probe has already kept the custom pose.
    pub(crate) fn can_cull_sprite(
        &mut self,
        sheet: &Sheet,
        cell: u32,
        max_density: u8,
        defer: bool,
    ) -> bool {
        let Some(bytes) = self.sprite_min_bytes(sheet, cell, max_density) else {
            return false;
        };
        if defer && bytes != 0 {
            self.deferred.insert((sheet.id, cell), bytes);
            self.deferred_bytes += bytes;
        }
        true
    }

    pub(crate) fn clear_deferred_sprites(&mut self) {
        self.deferred.clear();
        self.deferred_bytes = 0;
    }

    /// Required sprite replacements can step down to any cheaper density before
    /// the painter falls back to the SHP. Optional effects request one density
    /// directly and skip the frame on failure.
    pub(crate) fn try_get_sprite(
        &mut self,
        scene: &mut Scene,
        sheet: &Sheet,
        cell: u32,
        max_density: u8,
    ) -> Option<u32> {
        if let Some(bytes) = self.deferred.remove(&(sheet.id, cell)) {
            self.deferred_bytes -= bytes;
        }
        (1..=sheet.scale.min(max_density.clamp(1, 4)))
            .rev()
            .find_map(|d| self.try_get_scaled(scene, sheet, cell, d))
    }

    /// Fallible density-keyed lookup/upload respecting the CPU pixel budget BEFORE
    /// cropping or allocating pixel buffers. Uses `Scene::put_rgba_scaled_owned`
    /// for exact `5N` pixel bytes on both plain and team-keyed sheets.
    pub(crate) fn try_get_scaled(
        &mut self,
        scene: &mut Scene,
        sheet: &Sheet,
        cell: u32,
        max_density: u8,
    ) -> Option<u32> {
        let d = sheet.scale.min(max_density.clamp(1, 4)).max(1);
        let key = (sheet.id, cell, d);
        if let Some(&id) = self.entries.get(&key) {
            return Some(id);
        }
        let need_bytes = self.upload_bytes(sheet, d)?;
        let (w, h, pixels, indices) = crop_cell_at_density(sheet, cell, d);
        let reuse = self.free_slots.pop();
        let Some(id) = scene.put_rgba_scaled_owned(reuse, w, h, d, pixels, indices) else {
            if let Some(r) = reuse {
                self.free_slots.push(r);
            }
            return None;
        };
        self.cpu_bytes = self.cpu_bytes.saturating_add(need_bytes);
        self.slot_bytes.insert(id, need_bytes);
        self.entries.insert(key, id);
        Some(id)
    }

    /// Fallible lookup/upload at the sheet's native density.
    #[cfg(test)]
    pub(crate) fn try_get(&mut self, scene: &mut Scene, sheet: &Sheet, cell: u32) -> Option<u32> {
        self.try_get_scaled(scene, sheet, cell, sheet.scale)
    }

    /// Compatibility getter at native density; falls back to the lazy `1×1`
    /// transparent slot if the CPU pixel budget is exhausted.
    #[cfg(test)]
    pub(crate) fn get(&mut self, scene: &mut Scene, sheet: &Sheet, cell: u32) -> u32 {
        if let Some(id) = self.try_get(scene, sheet, cell) {
            id
        } else {
            self.ensure_fallback_1x1(scene)
        }
    }

    /// Zero-excess per-slot in-place tier downgrade (`d > max_scale` -> `max_scale`).
    /// For each HD slot without an already-resident target-density copy, frees the
    /// old HD slot's buffers FIRST via `Scene::clear_image_slot_preserving_rgba_tag`
    /// (`>= 20N` bytes freed) before cropping and writing its replacement IN PLACE
    /// via `Scene::put_rgba_scaled_owned` (exact `5N` bytes, zero `6N` spike).
    /// When a lowered cap leaves `cpu_bytes + 5N > cpu_cap`, remaps retained
    /// references to the lazy `1×1` fallback slot with zero new pixel allocations.
    pub(crate) fn downgrade_in_place_for_tier<'a, F>(
        &mut self,
        scene: &mut Scene,
        max_scale: u8,
        mut lookup_sheet: F,
    ) -> DowngradeReport
    where
        F: FnMut(usize) -> Option<&'a Sheet>,
    {
        let target_d = max_scale.clamp(1, 4);
        let hd_keys: Vec<(usize, u32, u8)> = self
            .entries
            .keys()
            .copied()
            .filter(|&(_, _, d)| d > target_d)
            .collect();
        let mut report = DowngradeReport::default();
        for (sheet_id, cell, d) in hd_keys {
            let Some(id_hd) = self.entries.remove(&(sheet_id, cell, d)) else {
                continue;
            };
            if let Some(&existing_id) = self.entries.get(&(sheet_id, cell, target_d)) {
                report.duplicate_remap.insert(id_hd, existing_id);
                report.redundant_hd_ids.push(id_hd);
                continue;
            }
            // Free the old HD slot's buffers FIRST (`>= 20N` bytes for d >= 2).
            let freed = scene.clear_image_slot_preserving_rgba_tag(id_hd);
            let charged = self.slot_bytes.remove(&id_hd).unwrap_or(freed);
            self.cpu_bytes = self.cpu_bytes.saturating_sub(charged);

            if let Some(sheet) = lookup_sheet(sheet_id) {
                let eff_d = sheet.scale.min(target_d).max(1);
                let tw = (sheet.logical_size.0 as usize).saturating_mul(usize::from(eff_d));
                let th = (sheet.logical_size.1 as usize).saturating_mul(usize::from(eff_d));
                let need_bytes = tw.saturating_mul(th).saturating_mul(5);
                if need_bytes > 0 && self.cpu_bytes.saturating_add(need_bytes) <= self.cpu_cap {
                    let (w, h, pixels, indices) = crop_cell_at_density(sheet, cell, eff_d);
                    if let Some(written_id) =
                        scene.put_rgba_scaled_owned(Some(id_hd), w, h, eff_d, pixels, indices)
                    {
                        debug_assert_eq!(written_id, id_hd);
                        self.cpu_bytes = self.cpu_bytes.saturating_add(need_bytes);
                        self.slot_bytes.insert(id_hd, need_bytes);
                        self.entries.insert((sheet_id, cell, eff_d), id_hd);
                        report.downgraded_in_place += 1;
                        continue;
                    }
                }
            }
            // Zero-headroom or missing sheet: leave `id_hd` cleared (0 bytes) and
            // remap retained references to the lazy 1×1 transparent fallback slot.
            let fb_id = self.ensure_fallback_1x1(scene);
            report.duplicate_remap.insert(id_hd, fb_id);
            report.redundant_hd_ids.push(id_hd);
            report.fallback_count += 1;
            self.warning.get_or_insert_with(|| {
                "glasnost-art sheet downgrade hit CPU pixel cap, using transparent fallback".into()
            });
        }
        report
    }

    /// Empties redundant old HD slots AFTER callers have applied `duplicate_remap`
    /// across retained item lists.
    pub(crate) fn release_redundant_slots(&mut self, scene: &mut Scene, ids: &[u32]) {
        for &id in ids {
            let freed = scene.clear_image_slot_preserving_rgba_tag(id);
            let charged = self.slot_bytes.remove(&id).unwrap_or(freed);
            self.cpu_bytes = self.cpu_bytes.saturating_sub(charged);
            if !self.free_slots.contains(&id) {
                self.free_slots.push(id);
            }
        }
    }

    /// Round 16 F03: At Tier 2, invalidates unused `1×` (and any other) optional
    /// VFX/status frame mappings and releases BOTH coverage and RGBA planes from
    /// `Scene` before GPU preflight, while protecting shared IDs referenced by
    /// retained art and surviving decals.
    pub(crate) fn evict_unused_optional_for_tier2(
        &mut self,
        scene: &mut Scene,
        protected_ids: &HashSet<u32>,
    ) -> usize {
        let mut evicted_ids = Vec::new();
        self.entries.retain(|_, &mut id| {
            if protected_ids.contains(&id) {
                return true;
            }
            evicted_ids.push(id);
            false
        });
        let count = evicted_ids.len();
        self.release_redundant_slots(scene, &evicted_ids);
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    #[allow(clippy::too_many_arguments)]
    fn make_sheet(
        id: usize,
        w: u32,
        h: u32,
        columns: u32,
        rows: u32,
        scale: u8,
        team: Option<[u8; 3]>,
        fill: impl Fn(u32, u32) -> [u8; 4],
    ) -> Sheet {
        let img = Arc::new(RgbaImage::from_fn(w, h, |x, y| Rgba(fill(x, y))));
        let cw = w / columns;
        let ch = h / rows;
        let lw = (cw / u32::from(scale)) as i32;
        let lh = (ch / u32::from(scale)) as i32;
        Sheet {
            id,
            layer: None,
            entry: 1,
            image: img,
            columns,
            start: 0,
            end: (columns * rows) as usize,
            repeat: false,
            physical_size: (cw, ch),
            logical_size: (lw, lh),
            scale,
            offset: (0, 0),
            team,
        }
    }

    #[test]
    fn only_required_sprites_retry_cheaper_densities_and_reuse_the_cached_cell() {
        let sheet = make_sheet(1, 8, 8, 1, 1, 4, None, |_, _| [5, 15, 25, 255]);
        let mut scene = Scene::default();
        let cap = 6 * 6 * 5;
        let mut frames = Frames::with_cap(cap);
        assert_eq!(frames.sprite_min_bytes(&sheet, 0, 4), Some(2 * 2 * 5));
        assert_eq!(frames.cpu_bytes(), 0);
        assert_eq!(frames.len(), 0);
        assert_eq!(frames.try_get_scaled(&mut scene, &sheet, 0, 4), None);
        assert!(scene.images.is_empty());
        let id = frames.try_get_sprite(&mut scene, &sheet, 0, 4).unwrap();
        assert_eq!(scene.image_scale(id), 3);
        assert_eq!(frames.sprite_min_bytes(&sheet, 0, 4), Some(0));
        assert_eq!(frames.sprite_min_bytes(&sheet, 0, 1), None);
        assert_eq!(frames.try_get_sprite(&mut scene, &sheet, 0, 4), Some(id));
        assert_eq!(frames.try_get_scaled(&mut scene, &sheet, 0, 4), None);
        assert_eq!(frames.try_get_sprite(&mut scene, &sheet, 0, 1), None);
        assert_eq!(frames.cpu_bytes(), cap);
        assert_eq!(frames.len(), 1);
        assert!(frames.fallback_1x1_id().is_none());
    }

    #[test]
    fn deploy_probe_holds_only_minimum_headroom_until_playback() {
        let sheet = make_sheet(1, 12, 4, 3, 1, 2, None, |_, _| [5, 15, 25, 255]);
        let mut scene = Scene::default();
        let cell_bytes = 2 * 2 * 5;
        let mut frames = Frames::with_cap(2 * cell_bytes);
        for _ in 0..2 {
            assert!(frames.can_cull_sprite(&sheet, 0, 2, true));
        }
        assert!(frames.can_cull_sprite(&sheet, 1, 2, false));
        assert_eq!(frames.cpu_bytes(), 0);
        assert_eq!(frames.len(), 0);
        assert!(scene.images.is_empty());
        // A different sprite can spend the other cell's worth, but the
        // final unrestricted playback still gets its 1× replacement.
        assert!(frames.try_get_sprite(&mut scene, &sheet, 1, 2).is_some());
        assert_eq!(frames.try_get_sprite(&mut scene, &sheet, 2, 2), None);
        assert!(frames.can_cull_sprite(&sheet, 0, 2, true));
        let id = frames.try_get_sprite(&mut scene, &sheet, 0, 2).unwrap();
        assert_eq!(scene.image_scale(id), 1);
        assert_eq!(frames.cpu_bytes(), 2 * cell_bytes);

        let mut frames = Frames::with_cap(cell_bytes);
        assert!(frames.can_cull_sprite(&sheet, 0, 2, true));
        frames.clear_deferred_sprites();
        assert!(frames.try_get_sprite(&mut scene, &sheet, 2, 2).is_some());
    }

    #[test]
    fn f04_unused_fallback_keeps_scene_empty_and_preserves_cold_capacity() {
        let scene = Scene::default();
        let frames = Frames::default();
        assert!(frames.fallback_1x1_id().is_none());
        assert!(scene.images.is_empty());
        assert!(!scene.has_scaled_images());
    }

    #[test]
    fn f01_f08_cell_coverage_matches_compositor_center_sampling_and_clip_rect() {
        // 2x 64x64 physical cell (32x32 logical) with ONLY texel (0,0) opaque.
        // At 2x native density (0,0) is sampled -> covered.
        // At 1x density center-sampling reads (2x+1, 2y+1) -> (1,1) is transparent -> NOT covered!
        let sheet = make_sheet(1, 64, 64, 1, 1, 2, None, |x, y| {
            if x == 0 && y == 0 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 0, 0]
            }
        });
        assert!(sheet.cell_has_coverage(0));
        assert!(sheet.cell_has_coverage_in_rect(0, 2, (0, 0, 32, 32)));
        assert!(!sheet.cell_has_coverage_in_rect(0, 1, (0, 0, 32, 32)));
        // Clipped rect excluding (0,0) has no coverage even at 2x.
        assert!(!sheet.cell_has_coverage_in_rect(0, 2, (1, 0, 32, 32)));
        assert!(!sheet.cell_has_coverage_in_rect(0, 2, (0, 1, 32, 32)));
    }

    #[test]
    fn frames_5n_in_place_downgrade_plain_and_team_keyed_and_f09_lowered_cap_fallback() {
        // 2x team-keyed 64x64 logical (128x128 physical) cell:
        // 1x N = 64*64 = 4096 pixels => 5N = 20,480 bytes.
        // 2x physical = 128*128 = 16,384 pixels => 5 * 16,384 = 81,920 bytes.
        let team = [255, 0, 255];
        let team_sheet = make_sheet(10, 128, 128, 1, 1, 2, Some(team), |x, y| {
            if (x + y) % 2 == 0 {
                [255, 0, 255, 200]
            } else {
                [10, 20, 30, 120]
            }
        });
        let plain_sheet = make_sheet(11, 128, 128, 1, 1, 2, None, |_, _| [40, 80, 120, 255]);

        let mut scene = Scene::default();
        // Exact cap for 2x team + 2x plain = 2 * 81,920 = 163,840 bytes (0 headroom above 2x!).
        let mut frames = Frames::with_cap(163_840);
        let id_team = frames.try_get(&mut scene, &team_sheet, 0).unwrap();
        let id_plain = frames.try_get(&mut scene, &plain_sheet, 0).unwrap();
        assert_eq!(frames.cpu_bytes(), 163_840);
        assert_eq!(scene.image_scale(id_team), 2);
        assert_eq!(scene.image_scale(id_plain), 2);
        assert!(frames.fallback_1x1_id().is_none());

        // Downgrade to 1x IN PLACE: frees >= 20N per slot BEFORE allocating 5N!
        let report = frames.downgrade_in_place_for_tier(&mut scene, 1, |id| match id {
            10 => Some(&team_sheet),
            11 => Some(&plain_sheet),
            _ => None,
        });
        assert_eq!(report.downgraded_in_place, 2);
        assert_eq!(report.fallback_count, 0);
        assert!(report.duplicate_remap.is_empty());
        assert_eq!(frames.cpu_bytes(), 2 * 20_480);
        assert_eq!(scene.image_scale(id_team), 1);
        assert_eq!(scene.logical_size(id_team), (64, 64));
        assert_eq!(scene.images[id_team as usize].width(), 64);
        assert_eq!(scene.images[id_team as usize].height(), 64);
        // Verify swapped team index & coverage planes are bit-exact on team-keyed sheet!
        // At 1x, (dx=0, dy=0) samples physical (1,1): (1+1)%2 == 0 => team RGB [255,0,255], alpha 200, index 23.
        let cov = scene.images[id_team as usize].pixels();
        let rgb_idx = scene.rgb_indices(id_team).unwrap();
        assert_eq!(cov[0], 200);
        assert_eq!(rgb_idx[0], [255, 0, 255, 23]);
        // Fallback was never needed -> still None (F04).
        assert!(frames.fallback_1x1_id().is_none());

        // Fresh 1x crop under EXACT 5N cap (20,480 bytes) detects any 6N spike (F09).
        let mut exact_5n_scene = Scene::default();
        let mut exact_5n_frames = Frames::with_cap(20_480);
        let id_fresh = exact_5n_frames
            .try_get_scaled(&mut exact_5n_scene, &team_sheet, 0, 1)
            .expect("exact 5N budget must admit 1x team-keyed sheet without 6N spike");
        assert_eq!(exact_5n_frames.cpu_bytes(), 20_480);
        assert_eq!(exact_5n_scene.images[id_fresh as usize].pixels()[0], 200);
        assert_eq!(exact_5n_scene.rgb_indices(id_fresh).unwrap()[0][3], 23);

        // F09 lowered-cap zero-headroom downgrade: lower cap below 5N after 2x admission
        // so clearing 20N still leaves cpu_bytes + 5N > cap, forcing lazy 1x1 fallback!
        let mut z_scene = Scene::default();
        let mut z_frames = Frames::with_cap(81_920);
        let z_hd = z_frames.try_get(&mut z_scene, &team_sheet, 0).unwrap();
        assert!(z_frames.fallback_1x1_id().is_none());
        z_frames.set_cpu_cap(10_000); // Lower below 5N (20,480)!
        let z_report = z_frames
            .downgrade_in_place_for_tier(&mut z_scene, 1, |id| (id == 10).then_some(&team_sheet));
        assert_eq!(z_report.downgraded_in_place, 0);
        assert_eq!(z_report.fallback_count, 1);
        let fb = z_frames
            .fallback_1x1_id()
            .expect("lazy 1x1 fallback installed on first fallback use");
        assert_eq!(z_report.duplicate_remap.get(&z_hd), Some(&fb));
        assert_eq!(z_frames.cpu_bytes(), 0);
        assert_eq!(z_scene.images[z_hd as usize].width(), 0);
        z_frames.release_redundant_slots(&mut z_scene, &z_report.redundant_hd_ids);
        assert_eq!(z_frames.cpu_bytes(), 0);
    }

    #[test]
    fn f03_tier2_evicts_unused_optional_1x_sheets_while_protecting_retained_ids() {
        let s1 = make_sheet(1, 32, 32, 1, 1, 1, None, |_, _| [10, 20, 30, 255]);
        let s2 = make_sheet(2, 32, 32, 1, 1, 1, None, |_, _| [40, 50, 60, 255]);
        let mut scene = Scene::default();
        let mut frames = Frames::default();
        let id_keep = frames.try_get(&mut scene, &s1, 0).unwrap();
        let id_drop = frames.try_get(&mut scene, &s2, 0).unwrap();
        assert_eq!(frames.len(), 2);
        let mut protected = HashSet::new();
        protected.insert(id_keep);
        let evicted = frames.evict_unused_optional_for_tier2(&mut scene, &protected);
        assert_eq!(evicted, 1);
        assert_eq!(frames.len(), 1);
        assert_eq!(scene.images[id_keep as usize].width(), 32);
        assert_eq!(scene.images[id_drop as usize].width(), 0);
        assert!(scene.rgb_indices(id_drop).unwrap().is_empty());
        assert_eq!(frames.cpu_bytes(), 32 * 32 * 5);
    }
}
