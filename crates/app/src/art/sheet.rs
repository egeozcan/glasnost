//! Optional colour frames. Legacy SHP metadata remains authoritative for
//! animation, frame numbering and shadow/depth data (S-0102, S-0107, S-0108).

use std::{collections::BTreeMap, sync::Arc};

use glasnost_render::scene::Scene;
use image::RgbaImage;
use serde::Deserialize;

use super::resources::Result;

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
}

impl Grid {
    /// The frame grid can be checked without knowing the target SHP.
    pub(super) fn cell_size(&self, image: &RgbaImage) -> Result<(u32, u32)> {
        let (w, h) = image.dimensions();
        let (columns, rows) = self.dimensions()?;
        if !w.is_multiple_of(columns) || !h.is_multiple_of(rows) {
            return Err("grid must divide image dimensions exactly");
        }
        let (cw, ch) = (w / columns, h / rows);
        if cw > 512 || ch > 512 {
            return Err("sprite frame or offset exceeds 512 pixels");
        }
        Ok((cw, ch))
    }

    /// Validate what we know before opening the image or the target SHP.
    pub(super) fn dimensions(&self) -> Result<(u32, u32)> {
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
    image: Arc<RgbaImage>,
    columns: u32,
    start: usize,
    end: usize,
    repeat: bool,
    pub(crate) size: (i32, i32),
    pub(crate) offset: (i32, i32),
    team: Option<[u8; 3]>,
}

impl Sheet {
    pub(super) fn new(
        id: usize,
        image: Arc<RgbaImage>,
        frames: usize,
        grid: Grid,
        remaining: &mut u64,
    ) -> Result<Self> {
        let (w, h) = image.dimensions();
        let (columns, rows) = grid.dimensions()?;
        let (cw, ch) = grid.cell_size(&image)?;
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
            image,
            columns,
            start,
            end: if repeat { frames } else { start + cells },
            repeat,
            size: (cw as i32, ch as i32),
            offset: (grid.offset[0], grid.offset[1]),
            team: grid.team_color,
        })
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
            let (w, h) = (sheet.size.0 as u32, sheet.size.1 as u32);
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
                .add_rgba(w, h, pixels, indices.as_deref())
                .expect("validated sheet cell")
        })
    }
}
