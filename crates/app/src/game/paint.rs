//! Turns the interface's draw lists (`glasnost_ui::draw`) into quads of
//! the 2D batch (`glasnost_render::batch2d`): our bitmap font's glyphs and
//! the registered sprite frames live in one index atlas, RGBA images (the
//! battlefield, the radar) are drawn whole. The same quads are drawn on
//! the GPU by the client and on the CPU by [`Painter::reference`] for
//! tests and local snapshots.

use std::collections::{BTreeMap, BTreeSet};

use glasnost_fmt::image::IndexedImage;
use glasnost_render::batch2d::{self, Atlas, CpuImage, MODE_SOLID, Quad, RgbaAtlas};
use glasnost_ui::draw::{DrawList, Prim, Rgba, TEXT_MED_PCT};
use glasnost_ui::font;
use glasnost_ui::geom::{Rect, Scale};

/// A registered sprite frame and its location in the UI textures.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SpriteFrame {
    Indexed {
        region: [i32; 4],
        row: u32,
    },
    Rgba {
        size: (i32, i32),
        base: u32,
    },
    HdRgba {
        page: u32,
        src: [i32; 4],
        logical: (i32, i32),
    },
}

/// How a hatch can be tiled without changing the coverage of the
/// original one-pixel lines under enclosing scales and clips.
#[derive(Clone, Copy)]
enum Tiling {
    Plain,
    /// A clip or integral transform already encloses these tiles.
    Whole,
    Fractional {
        period: i32,
        start: i32,
    },
    Lines,
}

impl Tiling {
    fn enter_layer(self, scale: &Scale) -> Self {
        if scale.is_one() {
            return self;
        }
        // A tile is sampled only once. Lines round at every layer, and
        // even a translation can shift the next layer's sampling period.
        if !matches!(self, Self::Plain) || scale.percent < 100 {
            return Self::Lines;
        }
        match scale.percent % 100 {
            0 => Self::Whole,
            25 => Self::Fractional {
                period: 4,
                start: 1,
            },
            50 => Self::Fractional {
                period: 2,
                start: 0,
            },
            75 => Self::Fractional {
                period: 4,
                start: 3,
            },
            _ => Self::Lines,
        }
    }

    fn enter_clip(self) -> Self {
        match self {
            Self::Plain | Self::Whole => Self::Whole,
            _ => Self::Lines,
        }
    }

    /// Nearest sampling repeats source widths 1,1,2,1 at 125%, 1,2 at 150%
    /// and 2,1,2,2 at 175%. Each extra 100% adds one to every width.
    /// Tile whole periods where Scale::rect produces the same sequence
    /// and draw the few leading and trailing pixels as narrow strips.
    fn span(self, at: i32, available: i32) -> i32 {
        if let Self::Fractional { period, start } = self {
            if at.rem_euclid(period) != start {
                return 1;
            }
            return (available / period * period).max(1);
        }
        available
    }
}

/// Tile dimensions for the pre-baked diagonal hatch masks in the atlas.
/// Both width and height are multiples of the step; an extra `step` columns
/// allow any phase `0..step` to be selected by offsetting `src.x`.
const HATCH6_W: i32 = 72;
const HATCH6_H: i32 = 54;
const HATCH12_W: i32 = 96;
const HATCH12_H: i32 = 60;

/// The atlas, palettes and images the quads refer to.
pub struct Painter {
    /// Glyphs and sprite frames (palette indices).
    pub atlas: Atlas,
    /// Palette rows (256 RGBA entries each).
    pub palettes: Vec<[u8; 1024]>,
    /// Whether the palettes changed since the GPU copy. The atlas keeps
    /// its own changed rows ([`Atlas::dirty`]), so a new sprite frame does
    /// not send the palettes again (design: render (#123)).
    pub dirty: bool,
    /// Flat O(1) ASCII glyph lookup table; index 128 holds the `'?'` fallback
    /// for non-ASCII characters, matching `font::ADVANCES`.
    glyphs: Box<[Option<[i32; 4]>; 129]>,
    /// Flat O(1) ASCII medium-glyph lookup table; index 128 holds the `'?'` fallback.
    med_glyphs: Box<[Option<[i32; 4]>; 129]>,
    /// Full-size atlas regions paired with their hand-drawn 150% masks.
    /// A glyph cropped by a clip no longer has a matching region.
    scaled_glyphs: BTreeMap<[i32; 4], [i32; 4]>,
    /// Pre-baked step-6 diagonal hatch mask (`(HATCH6_W + 6) × HATCH6_H`).
    hatch6: Option<[i32; 4]>,
    /// Pre-baked step-12 diagonal hatch mask (`(HATCH12_W + 12) × HATCH12_H`).
    hatch12: Option<[i32; 4]>,
    sprites: BTreeMap<(u32, u32), SpriteFrame>,
    /// Sprite frames the full atlas did not take (design: render (#103)).
    failed: BTreeSet<(u32, u32)>,
    images: BTreeMap<u32, (i32, i32)>,
    /// Images that opt into HD Grid-first physical sampling (`MODE_IMAGE | HD_FLAG`).
    hd_images: BTreeSet<u32>,
    /// Dedicated paged `Rgba8Unorm` icon atlases for HD UI sprites (up to `MAX_ICON_PAGES`).
    pub icon_pages: Vec<RgbaAtlas>,
}

impl Default for Painter {
    fn default() -> Self {
        Self::new()
    }
}

fn r4(r: Rect) -> [i32; 4] {
    [r.x, r.y, r.w, r.h]
}

fn add_hatch_tile(atlas: &mut Atlas, tile_w: i32, tile_h: i32, step: i32) -> Option<[i32; 4]> {
    let w = (tile_w + step) as u32;
    let h = tile_h as u32;
    let mut px = vec![0u8; (w * h) as usize];
    for y in 0..tile_h {
        for x in 0..(tile_w + step) {
            if (x + y).rem_euclid(step) == 0 {
                px[(y as u32 * w + x as u32) as usize] = 1;
            }
        }
    }
    atlas.add(w, h, &px)
}

/// Clips any quad (solid, 1:1 sprite/glyph, scaled glyph, or stretched image)
/// to `clip`, adjusting `src` proportionally when destination and source sizes
/// differ. Returns `None` when nothing remains inside `clip`.
fn clip_any(q: Quad, clip: [i32; 4]) -> Option<Quad> {
    if !q.drawable() {
        return None;
    }
    if q.is_hd() {
        return batch2d::clip_hd(q, clip);
    }
    let [x, y, w, h] = q.dst;
    let x0 = x.max(clip[0]);
    let y0 = y.max(clip[1]);
    let x1 = (x + w).min(clip[0] + clip[2]);
    let y1 = (y + h).min(clip[1] + clip[3]);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    if q.mode() == MODE_SOLID {
        let mut out = q;
        out.dst = [x0, y0, x1 - x0, y1 - y0];
        out.full_dst = out.dst;
        return Some(out);
    }
    if q.src[2] == w && q.src[3] == h {
        return batch2d::clip(q, clip);
    }
    let [sx, sy, sw, sh] = q.src;
    let sx0 = sx + ((i64::from(x0 - x) * i64::from(sw)) / i64::from(w)) as i32;
    let sy0 = sy + ((i64::from(y0 - y) * i64::from(sh)) / i64::from(h)) as i32;
    let sx1 = sx + ((i64::from(x1 - x) * i64::from(sw) + i64::from(w) - 1) / i64::from(w)) as i32;
    let sy1 = sy + ((i64::from(y1 - y) * i64::from(sh) + i64::from(h) - 1) / i64::from(h)) as i32;
    let sx0 = sx0.clamp(sx, sx + sw - 1);
    let sy0 = sy0.clamp(sy, sy + sh - 1);
    let sx1 = sx1.clamp(sx0 + 1, sx + sw);
    let sy1 = sy1.clamp(sy0 + 1, sy + sh);
    let mut out = q;
    out.dst = [x0, y0, x1 - x0, y1 - y0];
    out.src = [sx0, sy0, sx1 - sx0, sy1 - sy0];
    Some(out)
}

impl Painter {
    /// A painter with the interface font in its atlas and one grey palette
    /// row.
    pub fn new() -> Self {
        Self::with_side(batch2d::ATLAS_SIZE)
    }

    /// A painter like [`Painter::new`] whose atlas is `side` × `side`: the
    /// GPU atlas's side (design: render (#103)).
    pub fn with_side(side: u32) -> Self {
        let mut atlas = Atlas::new(side);
        let mut glyphs = Box::new([None; 129]);
        for g in font::glyphs() {
            if g.width == 0 {
                continue;
            }
            let px: Vec<u8> = g.mask.iter().map(|&b| u8::from(b)).collect();
            if let Some(r) = atlas.add(g.width as u32, font::GLYPH_ROWS as u32, &px)
                && (g.ch as usize) < 128
            {
                glyphs[g.ch as usize] = Some(r);
            }
        }
        let mut med_glyphs = Box::new([None; 129]);
        let mut scaled_glyphs = BTreeMap::new();
        for g in font::med_glyphs() {
            if g.width == 0 {
                continue;
            }
            let px: Vec<u8> = g.mask.iter().map(|&b| u8::from(b)).collect();
            if let Some(r) = atlas.add(g.width as u32, font::MED_GLYPH_ROWS as u32, &px)
                && (g.ch as usize) < 128
            {
                med_glyphs[g.ch as usize] = Some(r);
                if let Some(base) = glyphs[g.ch as usize]
                    && r[2] <= base[2] * TEXT_MED_PCT / 100
                    && r[3] == base[3] * TEXT_MED_PCT / 100
                {
                    scaled_glyphs.insert(base, r);
                }
            }
        }
        for face in [&mut glyphs, &mut med_glyphs] {
            let fallback = face[b'?' as usize];
            for slot in face.iter_mut() {
                if slot.is_none() {
                    *slot = fallback;
                }
            }
            face[b' ' as usize] = None;
        }

        let hatch6 = add_hatch_tile(&mut atlas, HATCH6_W, HATCH6_H, 6);
        let hatch12 = add_hatch_tile(&mut atlas, HATCH12_W, HATCH12_H, 12);

        let mut grey = [0u8; 1024];
        for i in 0..256 {
            grey[i * 4..i * 4 + 4].copy_from_slice(&[i as u8, i as u8, i as u8, 255]);
        }
        Self {
            atlas,
            palettes: vec![grey],
            dirty: true,
            glyphs,
            med_glyphs,
            scaled_glyphs,
            hatch6,
            hatch12,
            sprites: BTreeMap::new(),
            failed: BTreeSet::new(),
            images: BTreeMap::new(),
            hd_images: BTreeSet::new(),
            icon_pages: Vec::new(),
        }
    }

    /// Adds a palette row and returns its number.
    pub fn add_palette(&mut self, rgba: [u8; 1024]) -> u32 {
        self.palettes.push(rgba);
        self.dirty = true;
        (self.palettes.len() - 1) as u32
    }

    /// Registers frame `frame` of sprite `id`, drawn through palette `row`.
    /// Returns false when the atlas is full; the frame is then remembered
    /// as tried ([`Painter::tried_sprite`]) and the first such frame is
    /// logged (design: render (#103)).
    pub fn add_sprite(&mut self, id: u32, frame: u32, image: &IndexedImage, row: u32) -> bool {
        let Some(region) = self
            .atlas
            .add(image.width(), image.height(), image.pixels())
        else {
            if self.failed.is_empty() {
                log::warn!(
                    "the sprite atlas of {0} × {0} is full: a {1} × {2} frame and any later ones are not drawn",
                    self.atlas.size(),
                    image.width(),
                    image.height()
                );
            }
            self.failed.insert((id, frame));
            return false;
        };
        self.sprites
            .insert((id, frame), SpriteFrame::Indexed { region, row });
        true
    }

    /// Register a fitted cameo without consuming any of the index atlas.
    /// Even a full set leaves room for the cursor and later UI palettes.
    pub(crate) fn add_rgba_icon(&mut self, id: u32, image: &image::RgbaImage) -> bool {
        let base = self.palettes.len();
        let pixels = image.as_raw();
        if pixels.is_empty()
            || base + pixels.len().div_ceil(1024) > batch2d::ATLAS_SIZE as usize - 32
        {
            return false;
        }
        for bytes in pixels.chunks(1024) {
            let mut row = [0; 1024];
            row[..bytes.len()].copy_from_slice(bytes);
            self.add_palette(row);
        }
        let size = (image.width() as i32, image.height() as i32);
        self.sprites.insert(
            (id, 0),
            SpriteFrame::Rgba {
                size,
                base: base as u32,
            },
        );
        true
    }

    /// Registers an HD RGBA cameo into the dedicated paged `Rgba8Unorm` icon
    /// atlases, storing its physical region separately from its logical 1×
    /// sidebar dimensions `logical`.
    pub(crate) fn add_hd_rgba_icon(
        &mut self,
        id: u32,
        logical: (i32, i32),
        image: &image::RgbaImage,
    ) -> bool {
        let (w, h) = image.dimensions();
        let page_side = self.atlas.size().min(batch2d::ATLAS_SIZE);
        if w == 0 || h == 0 || w > page_side || h > page_side || logical.0 <= 0 || logical.1 <= 0 {
            return false;
        }
        let pixels = image.as_raw();
        for (idx, page) in self.icon_pages.iter_mut().enumerate() {
            if let Some(src) = page.add(w, h, pixels) {
                self.sprites.insert(
                    (id, 0),
                    SpriteFrame::HdRgba {
                        page: idx as u32,
                        src,
                        logical,
                    },
                );
                return true;
            }
        }
        if self.icon_pages.len() >= batch2d::MAX_ICON_PAGES {
            return false;
        }
        let mut page = RgbaAtlas::new(page_side);
        let Some(src) = page.add(w, h, pixels) else {
            return false;
        };
        let page_id = self.icon_pages.len() as u32;
        self.icon_pages.push(page);
        self.sprites.insert(
            (id, 0),
            SpriteFrame::HdRgba {
                page: page_id,
                src,
                logical,
            },
        );
        true
    }

    /// Marks every retained HD icon page dirty so a recreated GPU device
    /// uploads them all again.
    pub fn touch_icon_pages(&mut self) {
        for page in &mut self.icon_pages {
            page.touch();
        }
    }

    /// Whether frame `frame` of sprite `id` is registered.
    pub fn has_sprite(&self, id: u32, frame: u32) -> bool {
        self.sprites.contains_key(&(id, frame))
    }

    /// Whether frame `frame` of sprite `id` was registered or failed to be:
    /// a frame the full atlas did not take is not decoded and offered again
    /// each frame (design: render (#103)).
    pub fn tried_sprite(&self, id: u32, frame: u32) -> bool {
        self.has_sprite(id, frame) || self.failed.contains(&(id, frame))
    }

    /// Records the size of image `id` (its pixels are the client's), using
    /// legacy logical sampling.
    pub fn set_image_size(&mut self, id: u32, size: (i32, i32)) {
        self.images.insert(id, size);
        self.hd_images.remove(&id);
    }

    /// Records the size of image `id` and whether it uses HD physical sampling.
    pub fn set_image_hd(&mut self, id: u32, size: (i32, i32), hd: bool) {
        self.images.insert(id, size);
        if hd {
            self.hd_images.insert(id);
        } else {
            self.hd_images.remove(&id);
        }
    }

    /// Removes any registered size and HD sampling flag for image `id`.
    pub fn clear_image(&mut self, id: u32) {
        self.images.remove(&id);
        self.hd_images.remove(&id);
    }

    /// The quads of `list`, in order.
    pub fn quads(&self, list: &DrawList) -> Vec<Quad> {
        let mut out = Vec::new();
        self.quads_into(list, &mut out);
        out
    }

    /// Writes the quads of `list` into `out` (clearing `out` first) with zero
    /// intermediate allocations for nested [`Prim::Layer`] and [`Prim::Clip`].
    pub fn quads_into(&self, list: &DrawList, out: &mut Vec<Quad>) {
        out.clear();
        self.push_quads(list, out, Tiling::Plain);
    }

    fn push_quads(&self, list: &DrawList, out: &mut Vec<Quad>, tiling: Tiling) {
        for p in &list.prims {
            match p {
                Prim::Fill { rect, rgba } => {
                    if !rect.is_empty() {
                        out.push(Quad::solid(r4(*rect), *rgba));
                    }
                }
                Prim::Frame { rect, rgba } => {
                    let r = *rect;
                    if r.is_empty() {
                        continue;
                    }
                    // design: render (#151): each edge pixel once; a frame
                    // one pixel high or wide has no second row or column.
                    let bottom = i32::from(r.h > 1);
                    let right = i32::from(r.w > 1);
                    for e in [
                        Rect::new(r.x, r.y, r.w, 1),
                        Rect::new(r.x, r.bottom() - 1, r.w, bottom),
                        Rect::new(r.x, r.y + 1, 1, r.h - 2),
                        Rect::new(r.right() - 1, r.y + 1, right, r.h - 2),
                    ] {
                        if !e.is_empty() {
                            out.push(Quad::solid(r4(e), *rgba));
                        }
                    }
                }
                Prim::Text {
                    x,
                    y,
                    text,
                    rgba,
                    outline,
                    clip,
                } => {
                    // The outline first, at the eight neighbouring offsets
                    // of the whole line, so that no outline covers ink.
                    // design: readable text and display scale (lead's request 2026-11-10)
                    if let Some(o) = outline {
                        for (dx, dy) in [
                            (-1, -1),
                            (0, -1),
                            (1, -1),
                            (-1, 0),
                            (1, 0),
                            (-1, 1),
                            (0, 1),
                            (1, 1),
                        ] {
                            self.glyph_quads(out, (x + dx, y + dy), text, *o, *clip);
                        }
                    }
                    self.glyph_quads(out, (*x, *y), text, *rgba, *clip);
                }
                Prim::TextMed {
                    x,
                    y,
                    text,
                    rgba,
                    clip,
                } => {
                    self.med_glyph_quads(out, (*x, *y), text, *rgba, *clip);
                }
                Prim::Sprite {
                    id,
                    frame,
                    x,
                    y,
                    clip,
                } => {
                    if let Some(&s) = self.sprites.get(&(*id, *frame)) {
                        match s {
                            SpriteFrame::Indexed { region, row } => {
                                out.extend(batch2d::clip(
                                    Quad::sprite(*x, *y, region, row),
                                    r4(*clip),
                                ));
                            }
                            SpriteFrame::Rgba { size, base } => {
                                out.extend(batch2d::clip(
                                    Quad::rgba_sprite(*x, *y, size, base),
                                    r4(*clip),
                                ));
                            }
                            SpriteFrame::HdRgba { page, src, logical } => {
                                out.extend(batch2d::clip_hd(
                                    Quad::hd_rgba_sprite(*x, *y, logical, src, page),
                                    r4(*clip),
                                ));
                            }
                        }
                    }
                }
                Prim::Image { id, rect } => {
                    if let Some(&size) = self.images.get(id) {
                        let q = if self.hd_images.contains(id) {
                            Quad::hd_image(*id, size, r4(*rect))
                        } else {
                            Quad::image(*id, size, r4(*rect))
                        };
                        out.push(q);
                    }
                }
                Prim::Line { from, to, rgba } => batch2d::line_into(out, *from, *to, *rgba),
                Prim::Hatch {
                    rect,
                    step,
                    phase,
                    rgba,
                } => self.hatch_quads(out, *rect, *step, *phase, *rgba, tiling),
                Prim::Layer { scale, list } => {
                    // Clip before enlarging. For fractional text, scale the
                    // glyph's width and height independently of x/y parity.
                    let start = out.len();
                    self.push_quads(list, out, tiling.enter_layer(scale));
                    let mut write = start;
                    for read in start..out.len() {
                        let mut q = out[read];
                        let r = if q.mode_row == batch2d::MODE_GLYPH
                            && scale.percent % 100 != 0
                            && q.dst[2] == q.src[2]
                            && q.dst[3] == q.src[3]
                            && !self.is_hatch(q.src)
                        {
                            let mut glyph = Rect::new(
                                scale.x(q.dst[0]),
                                scale.y(q.dst[1]),
                                (q.dst[2] * scale.percent / 100).max(1),
                                (q.dst[3] * scale.percent / 100).max(1),
                            );
                            // Prefer the native face where it fits. Keep the
                            // original advance and centre the ink within it.
                            if scale.percent == TEXT_MED_PCT
                                && let Some(&med) = self.scaled_glyphs.get(&q.src)
                            {
                                q.src = med;
                                glyph.x += (glyph.w - med[2]) / 2;
                                glyph.w = med[2];
                            }
                            glyph
                        } else {
                            scale.rect(Rect::new(q.dst[0], q.dst[1], q.dst[2], q.dst[3]))
                        };
                        if !r.is_empty() {
                            q.dst = r4(r);
                            if q.is_hd() {
                                let full = scale.rect(Rect::new(
                                    q.full_dst[0],
                                    q.full_dst[1],
                                    q.full_dst[2],
                                    q.full_dst[3],
                                ));
                                q.full_dst = r4(full);
                            } else {
                                q.full_dst = q.dst;
                            }
                            out[write] = q;
                            write += 1;
                        }
                    }
                    out.truncate(write);
                }
                Prim::Clip { rect, list } => {
                    let c = r4(*rect);
                    let start = out.len();
                    self.push_quads(list, out, tiling.enter_clip());
                    let mut write = start;
                    for read in start..out.len() {
                        if let Some(clipped) = clip_any(out[read], c) {
                            out[write] = clipped;
                            write += 1;
                        }
                    }
                    out.truncate(write);
                }
            }
        }
    }

    /// Masks use glyph tinting but need the exact scaled edges of a fill.
    fn is_hatch(&self, src: [i32; 4]) -> bool {
        let inside = |r: [i32; 4]| {
            (r[0]..r[0] + r[2]).contains(&src[0]) && (r[1]..r[1] + r[3]).contains(&src[1])
        };
        self.hatch6.is_some_and(inside) || self.hatch12.is_some_and(inside)
    }

    fn hatch_quads(
        &self,
        out: &mut Vec<Quad>,
        rect: Rect,
        step: i32,
        phase: i32,
        rgba: Rgba,
        tiling: Tiling,
    ) {
        if rect.is_empty() || step <= 0 {
            return;
        }
        let phase = phase.rem_euclid(step);
        let tile = match step {
            6 => self.hatch6.map(|r| (r, HATCH6_W, HATCH6_H)),
            12 => self.hatch12.map(|r| (r, HATCH12_W, HATCH12_H)),
            _ => None,
        };
        if let Some((base, tw, th)) = tile
            && !matches!(tiling, Tiling::Lines)
        {
            let mut ty = 0;
            while ty < rect.h {
                let h = tiling.span(rect.y + ty, th.min(rect.h - ty));
                let mut tx = 0;
                while tx < rect.w {
                    let w = tiling.span(rect.x + tx, tw.min(rect.w - tx));
                    let sx_off = (tx + ty - phase).rem_euclid(step);
                    let src = [base[0] + sx_off, base[1], w, h];
                    out.push(Quad::glyph(rect.x + tx, rect.y + ty, src, rgba));
                    tx += w;
                }
                ty += h;
            }
            return;
        }
        Self::hatch_lines(out, rect, step, phase, rgba);
    }

    fn hatch_lines(out: &mut Vec<Quad>, rect: Rect, step: i32, phase: i32, rgba: Rgba) {
        if rect.is_empty() || step <= 0 {
            return;
        }
        let phase = phase.rem_euclid(step);
        let max_sum = rect.w + rect.h - 2;
        let mut k = phase;
        while k <= max_sum {
            let x0 = (k - (rect.h - 1)).max(0);
            let x1 = k.min(rect.w - 1);
            if x0 <= x1 {
                let y0 = k - x0;
                let y1 = k - x1;
                batch2d::line_into(
                    out,
                    (rect.x + x0, rect.y + y0),
                    (rect.x + x1, rect.y + y1),
                    rgba,
                );
            }
            let Some(next) = k.checked_add(step) else {
                break;
            };
            k = next;
        }
    }

    /// The glyph quads of one line of `text` at `at`, in `rgba`, clipped.
    fn glyph_quads(&self, out: &mut Vec<Quad>, at: (i32, i32), text: &str, rgba: Rgba, clip: Rect) {
        let mut cx = at.0;
        let c4 = r4(clip);
        for c in text.chars() {
            if let Some(region) = self.glyphs[(c as usize).min(128)] {
                out.extend(batch2d::clip(Quad::glyph(cx, at.1, region, rgba), c4));
            }
            cx += font::advance(c);
        }
    }

    /// The medium 7×10 glyph quads of one line of `text` at `at`, in `rgba`, clipped.
    fn med_glyph_quads(
        &self,
        out: &mut Vec<Quad>,
        at: (i32, i32),
        text: &str,
        rgba: Rgba,
        clip: Rect,
    ) {
        let mut cx = at.0;
        let c4 = r4(clip);
        for c in text.chars() {
            if let Some(region) = self.med_glyphs[(c as usize).min(128)] {
                out.extend(batch2d::clip(Quad::glyph(cx, at.1, region, rgba), c4));
            }
            cx += font::advance_med(c);
        }
    }

    /// The CPU drawing of `quads` over black, for tests and snapshots.
    pub fn reference(
        &self,
        quads: &[Quad],
        images: &BTreeMap<u32, CpuImage>,
        size: (i32, i32),
    ) -> Vec<u8> {
        self.reference_scaled(quads, images, size, 1, 1)
    }

    /// Physical-resolution CPU drawing matching `Batch2d::prepare_scaled`.
    pub fn reference_scaled(
        &self,
        quads: &[Quad],
        images: &BTreeMap<u32, CpuImage>,
        size: (i32, i32),
        display_factor: u32,
        map_scale: u32,
    ) -> Vec<u8> {
        let pages: BTreeMap<u32, CpuImage> = self
            .icon_pages
            .iter()
            .enumerate()
            .map(|(i, p)| (i as u32, p.as_cpu_image()))
            .collect();
        batch2d::reference_scaled(
            quads,
            &self.atlas,
            &self.palettes,
            images,
            &pages,
            size.0,
            size.1,
            display_factor,
            map_scale,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_ui::draw::colour;
    use glasnost_ui::geom::Point;

    /// design: render (#123): a sprite frame changes the atlas and leaves
    /// the palettes as they were sent; a palette row marks the palettes.
    #[test]
    fn a_sprite_leaves_the_palettes_clean() {
        let mut p = Painter::new();
        p.dirty = false;
        p.atlas.uploaded();
        let frame = IndexedImage::new(3, 2, vec![1, 2, 3, 4, 5, 6]).unwrap();
        assert!(p.add_sprite(1, 0, &frame, 0));
        assert!(p.atlas.dirty(), "the atlas changed");
        assert!(!p.dirty, "the palettes did not");
        p.add_palette([7; 1024]);
        assert!(p.dirty, "a palette row marks the palettes");
    }

    #[test]
    fn text_frames_and_images_become_quads() {
        let mut p = Painter::new();
        let mut d = DrawList::new();
        d.fill(Rect::new(0, 0, 40, 20), colour::PANEL);
        d.frame(Rect::new(0, 0, 40, 20), colour::EDGE);
        d.text(2, 2, "Hi", colour::TEXT, Rect::new(0, 0, 40, 20));
        d.image(9, Rect::new(10, 10, 8, 8));
        let q = p.quads(&d);
        // One fill, four edges, two glyphs; the unregistered image is left out.
        assert_eq!(q.len(), 7);
        p.set_image_size(9, (2, 2));
        let q = p.quads(&d);
        assert_eq!(q.len(), 8);
        p.clear_image(9);
        assert_eq!(p.quads(&d).len(), 7);
        p.set_image_hd(9, (2, 2), true);
        assert_eq!(p.quads(&d).len(), 8);
        p.clear_image(9);
        assert_eq!(p.quads(&d).len(), 7);
        p.set_image_size(9, (2, 2));
        let q = p.quads(&d);
        assert_eq!(q.len(), 8);
        let mut images = BTreeMap::new();
        images.insert(
            9,
            CpuImage {
                w: 2,
                h: 2,
                rgba: vec![255; 16],
            },
        );
        let px = p.reference(&q, &images, (40, 20));
        // The image's corner is white; the panel's interior is the panel colour.
        assert_eq!(
            &px[(12 * 40 + 12) * 4..(12 * 40 + 12) * 4 + 3],
            &[255, 255, 255]
        );
        assert_eq!(
            &px[(18 * 40 + 30) * 4..(18 * 40 + 30) * 4 + 3],
            &colour::PANEL[..3]
        );
    }

    /// Outlined text (design: readable text and display scale, lead's
    /// request 2026-11-10): the ink stays where it was and every pixel
    /// next to it that is not ink is the outline colour.
    #[test]
    fn outlined_text_has_a_dark_ring_around_its_ink() {
        let p = Painter::new();
        let clip = Rect::new(0, 0, 20, 14);
        let mut plain = DrawList::new();
        plain.fill(clip, [200, 200, 200, 255]);
        plain.text(3, 2, "I", colour::TEXT, clip);
        let mut ringed = DrawList::new();
        ringed.fill(clip, [200, 200, 200, 255]);
        ringed.text_outlined(3, 2, "I", colour::TEXT, clip);
        let q = p.quads(&ringed);
        // One fill, eight outline glyphs, one ink glyph.
        assert_eq!(q.len(), 10);
        let a = p.reference(&p.quads(&plain), &BTreeMap::new(), (20, 14));
        let b = p.reference(&q, &BTreeMap::new(), (20, 14));
        let ink = |px: &[u8], x: i32, y: i32| {
            let at = ((y * 20 + x) * 4) as usize;
            (0..20).contains(&x) && (0..14).contains(&y) && px[at..at + 3] == colour::TEXT[..3]
        };
        let (mut inked, mut ringed_px) = (0, 0);
        for y in 0..14 {
            for x in 0..20 {
                let at = ((y * 20 + x) * 4) as usize;
                assert_eq!(ink(&a, x, y), ink(&b, x, y), "the ink at {x},{y}");
                inked += i32::from(ink(&a, x, y));
                let near = (-1..=1).any(|dy| (-1..=1).any(|dx| ink(&a, x + dx, y + dy)));
                if near && !ink(&a, x, y) {
                    assert_eq!(&b[at..at + 3], &colour::OUTLINE[..3], "the ring at {x},{y}");
                    ringed_px += 1;
                }
            }
        }
        assert!(
            inked > 0 && ringed_px > inked,
            "{inked} ink, {ringed_px} ring"
        );
    }

    /// design: render (#151): a frame draws each pixel of its edge once,
    /// one pixel high or wide included (a translucent frame shows a pixel
    /// drawn twice)
    #[test]
    fn a_frame_draws_each_edge_pixel_once() {
        let p = Painter::new();
        for (w, h) in [(1, 1), (5, 1), (1, 5), (2, 2), (5, 4)] {
            let mut d = DrawList::new();
            d.frame(Rect::new(3, 2, w, h), colour::EDGE);
            let q = p.quads(&d);
            for y in 2..2 + h {
                for x in 3..3 + w {
                    let edge = x == 3 || y == 2 || x == 2 + w || y == 1 + h;
                    let covering = q
                        .iter()
                        .filter(|q| {
                            let [qx, qy, qw, qh] = q.dst;
                            (qx..qx + qw).contains(&x) && (qy..qy + qh).contains(&y)
                        })
                        .count();
                    assert_eq!(covering, usize::from(edge), "{w} × {h} at {x},{y}");
                }
            }
        }
    }

    #[test]
    fn a_scaled_layer_enlarges_its_quads_after_clipping() {
        let p = Painter::new();
        let mut inner = DrawList::new();
        inner.fill(Rect::new(10, 4, 5, 3), colour::PANEL);
        inner.text(0, 0, "Hi", colour::TEXT, Rect::new(0, 0, 3, 9));
        let plain = p.quads(&inner);
        let s = Scale::fit(200, (1280, 960));
        let mut d = DrawList::new();
        d.scaled(s, inner);
        let q = p.quads(&d);
        assert_eq!(q.len(), plain.len());
        assert_eq!(q[0].dst, [20, 8, 10, 6]);
        // The glyph clipped to 3 logical columns covers 6 screen columns and
        // keeps its 3 source columns.
        assert_eq!(q[1].dst[2], 6);
        assert_eq!(q[1].src[2], 3);
        assert_eq!(q[1].src, plain[1].src);
    }

    #[test]
    fn a_medium_layer_uses_native_glyphs_within_the_original_text_layout() {
        let p = Painter::new();
        let mut line = DrawList::new();
        let clip = Rect::new(
            0,
            0,
            font::advance('A') + font::advance('1') + font::advance('i') + 3,
            9,
        );
        line.text(0, 0, "A1iA", colour::TEXT, clip);
        let base = p.quads(&line);
        let scale = Scale::fit(150, (1280, 720));
        let mut scaled = DrawList::new();
        scaled.scaled(scale, line);
        let q = p.quads(&scaled);
        assert_eq!(q.len(), 4);
        for (glyph, ch) in q.iter().zip(b"A1") {
            assert_eq!(glyph.src, p.med_glyphs[usize::from(*ch)].unwrap());
            assert_eq!(glyph.dst[2..], glyph.src[2..]);
        }
        // The narrow i and the last A (cut by the clip) retain their masks.
        assert_eq!(q[2].src, base[2].src);
        assert_eq!(q[3].src, base[3].src);
        for (glyph, original) in q.iter().zip(base) {
            let [x, _, w, _] = original.dst;
            assert!(glyph.dst[0] >= scale.x(x));
            assert!(glyph.dst[0] + glyph.dst[2] <= scale.x(x + w));
        }
    }

    /// design: render (#103): a sprite frame the atlas cannot take is
    /// remembered as tried, so callers do not decode it again each frame;
    /// the atlas has the side asked for and still holds the font.
    #[test]
    fn a_full_atlas_is_tried_once() {
        let mut p = Painter::with_side(256);
        assert_eq!(p.atlas.size(), 256);
        let mut d = DrawList::new();
        d.text(0, 0, "Hi", colour::TEXT, Rect::new(0, 0, 40, 20));
        assert_eq!(p.quads(&d).len(), 2, "the font is in the atlas");
        let big = IndexedImage::new(300, 4, vec![1; 1200]).unwrap();
        assert!(!p.add_sprite(7, 0, &big, 0));
        assert!(!p.has_sprite(7, 0));
        assert!(p.tried_sprite(7, 0));
        assert!(!p.tried_sprite(7, 1));
        let small = IndexedImage::new(4, 4, vec![1; 16]).unwrap();
        assert!(p.add_sprite(7, 1, &small, 0));
        assert!(p.has_sprite(7, 1) && p.tried_sprite(7, 1));
    }

    #[test]
    fn modern_icons_leave_the_atlas_for_legacy_art_and_later_cursor_frames() {
        let mut p = Painter::with_side(256);
        let original = IndexedImage::new(32, 32, vec![4; 1024]).unwrap();
        assert!(p.add_sprite(10, 0, &original, 0));
        assert!(p.add_sprite(11, 0, &original, 0));
        p.atlas.uploaded();
        let img = image::RgbaImage::from_fn(68, 52, |x, y| {
            image::Rgba([x as u8, y as u8, 209, if x == 52 { 0 } else { 255 }])
        });
        for n in 0..128 {
            assert!(p.add_rgba_icon(100 + n, &img));
        }
        assert!(!p.atlas.dirty());
        assert!(p.has_sprite(10, 0) && p.has_sprite(11, 0));
        assert!(p.add_sprite(900, 3, &original, 0));
        let mut d = DrawList::new();
        d.sprite(227, 0, -49, -46, Rect::new(2, 1, 7, 3));
        let q = p.quads(&d);
        assert_eq!(q[0].dst, [2, 1, 7, 3]);
        let px = p.reference(&q, &BTreeMap::new(), (10, 5));
        assert_eq!(&px[12 * 4..12 * 4 + 3], &[51, 47, 209]);
        assert_eq!(&px[13 * 4..13 * 4 + 3], &[0, 0, 0]);
        assert_eq!(&px[38 * 4..38 * 4 + 3], &[57, 49, 209]);
    }

    #[test]
    fn sprites_are_clipped_and_use_their_row() {
        let mut p = Painter::new();
        let mut pal = [0u8; 1024];
        pal[4..8].copy_from_slice(&[10, 20, 30, 255]);
        let row = p.add_palette(pal);
        let img = IndexedImage::new(4, 4, vec![1; 16]).unwrap();
        assert!(p.add_sprite(3, 0, &img, row));
        let mut d = DrawList::new();
        d.sprite(3, 0, 0, 0, Rect::new(0, 0, 2, 4));
        let q = p.quads(&d);
        assert_eq!(q.len(), 1);
        assert_eq!(q[0].dst, [0, 0, 2, 4]);
        let px = p.reference(&q, &BTreeMap::new(), (4, 4));
        assert_eq!(&px[0..3], &[10, 20, 30]);
        assert_eq!(
            &px[3 * 4..3 * 4 + 3],
            &[0, 0, 0],
            "clipped column stays black"
        );
    }

    #[test]
    fn clipped_list_cuts_solids_images_and_scaled_text_to_viewport() {
        let mut p = Painter::new();
        p.set_image_size(9, (4, 4));
        let mut inner = DrawList::new();
        inner.fill(Rect::new(0, 0, 40, 20), colour::PANEL);
        inner.image(9, Rect::new(0, 0, 20, 20));
        inner.text_centred_scaled(Rect::new(0, 0, 40, 20), "Hi", colour::TEXT, 2);
        let mut d = DrawList::new();
        let clip = Rect::new(5, 4, 10, 12);
        d.clipped(clip, inner);
        let qs = p.quads(&d);
        assert!(!qs.is_empty());
        for q in &qs {
            assert!(q.dst[0] >= clip.x, "{q:?}");
            assert!(q.dst[1] >= clip.y, "{q:?}");
            assert!(q.dst[0] + q.dst[2] <= clip.right(), "{q:?}");
            assert!(q.dst[1] + q.dst[3] <= clip.bottom(), "{q:?}");
        }
        assert!(d.texts().contains(&"Hi"));
    }

    // Verbatim original `menu.rs` diagonal line loop for a full-width band
    // (step 12, phase 11).
    fn push_old_menu_band(d: &mut DrawList, band: Rect, rgba: Rgba) {
        for x in (-(band.h)..band.w).step_by(12) {
            d.line(
                (band.x + x, band.bottom() - 1),
                (band.x + x + band.h - 1, band.y),
                rgba,
            );
        }
    }

    // Clipped menu-band diagonal lines for arbitrary odd-origin rectangles
    // inside a larger canvas.
    fn push_old_menu_rect(d: &mut DrawList, band: Rect, rgba: Rgba) {
        let mut lines = DrawList::new();
        push_old_menu_band(&mut lines, band, rgba);
        d.clipped(band, lines);
    }

    // Verbatim original `hud.rs` placeholder cameo diagonal line loop
    // (step 6, phase 0), clipped strictly to `r`.
    fn push_old_cameo(d: &mut DrawList, r: Rect, rgba: Rgba) {
        for k in (0..r.w + r.h).step_by(6) {
            let first = (r.h - 1 - k).max(0);
            let last = (r.h - 1).min(r.w + r.h - 2 - k);
            if first > last {
                continue;
            }
            let at = |i: i32| (r.x + k - r.h + 1 + i, r.bottom() - 1 - i);
            d.line(at(first), at(last), rgba);
        }
    }

    // Two 2×1 cameos side by side. The first pixel must cover x=0..2
    // after 150% then 200%, and x=7..9 after a translation then 150%.
    fn nested_hatches() -> (DrawList, DrawList) {
        let scale = |percent, x| Scale {
            percent,
            at: Point::new(x, 0),
            ui: (10, 2),
        };
        let wrap = |ink: DrawList| {
            let mut out = DrawList::new();
            for (inner, outer) in [
                (scale(150, 0), scale(200, 0)),
                (scale(100, 5), scale(150, 0)),
            ] {
                let mut layer = DrawList::new();
                layer.scaled(inner, ink.clone());
                out.scaled(outer, layer);
            }
            out
        };
        let rect = Rect::new(0, 0, 2, 1);
        let mut legacy = DrawList::new();
        push_old_cameo(&mut legacy, rect, colour::PANEL);
        let mut current = DrawList::new();
        current.hatch(rect, 6, 0, colour::PANEL);
        (wrap(legacy), wrap(current))
    }

    #[test]
    fn nested_hatches_match_legacy_pixels() {
        let p = Painter::new();
        let (legacy, current) = nested_hatches();
        let pixels = |list| p.reference(&p.quads(list), &BTreeMap::new(), (10, 2));
        assert_eq!(pixels(&legacy), pixels(&current));
    }

    /// Hatch tiles (step 12 for menu bands, step 6 for placeholder cameos)
    /// must produce byte-for-byte identical pixels to the original diagonal
    /// `Prim::Line` loops on `Painter::reference` at 100% unscaled and at
    /// fractional and whole `Prim::Layer` scales (including odd origins and
    /// nested `Prim::Clip` rects), while keeping unclipped bands tiled.
    #[test]
    fn hatch_tiles_match_diagonal_lines_pixel_for_pixel() {
        let p = Painter::new();
        let empty = BTreeMap::new();

        // 1. 100% unscaled: verbatim menu bands (desktop h=44, compact portrait
        //    h=52, compact landscape h=38).
        for (w, h, band_y, band_h) in [(256, 120, 20, 44), (180, 100, 12, 52), (220, 90, 0, 38)] {
            let band = Rect::new(0, band_y, w, band_h);
            let mut old = DrawList::new();
            old.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
            old.fill(band, colour::PANEL);
            push_old_menu_band(&mut old, band, colour::RAISED);

            let mut new = DrawList::new();
            new.fill(Rect::new(0, 0, w, h), colour::BACKDROP);
            new.fill(band, colour::PANEL);
            new.hatch(band, 12, 11, colour::RAISED);

            let old_q = p.quads(&old);
            let new_q = p.quads(&new);
            assert!(
                new_q.len() * 20 < old_q.len(),
                "expected huge quad reduction: new={} old={}",
                new_q.len(),
                old_q.len()
            );
            assert_eq!(
                p.reference(&old_q, &empty, (w, h)),
                p.reference(&new_q, &empty, (w, h)),
                "100% menu band {w}x{h} band_y={band_y} band_h={band_h}"
            );
        }

        // 2. Real `Scale::fit` on full-width menu bands at even and odd
        //    widths, including fractional scales with a shifted origin.
        for (screen_w, screen_h) in [(1600, 1200), (1601, 1200)] {
            for pct in [125, 150, 175, 200, 250] {
                let scale = Scale::fit(pct, (screen_w, screen_h));
                assert_eq!(
                    scale.percent, pct,
                    "Scale::fit({pct}, ({screen_w}, {screen_h})) must not down-snap"
                );
                let band = Rect::new(0, 10, scale.ui.0, 44);
                let mut old_inner = DrawList::new();
                old_inner.fill(Rect::new(0, 0, scale.ui.0, 120), colour::BACKDROP);
                old_inner.fill(band, colour::PANEL);
                push_old_menu_band(&mut old_inner, band, colour::RAISED);
                let mut old = DrawList::new();
                old.scaled(scale, old_inner);

                let mut new_inner = DrawList::new();
                new_inner.fill(Rect::new(0, 0, scale.ui.0, 120), colour::BACKDROP);
                new_inner.fill(band, colour::PANEL);
                new_inner.hatch(band, 12, 11, colour::RAISED);
                let mut new = DrawList::new();
                new.scaled(scale, new_inner);

                let ref_size = (screen_w, 140);
                assert_eq!(
                    p.reference(&p.quads(&old), &empty, ref_size),
                    p.reference(&p.quads(&new), &empty, ref_size),
                    "Scale::fit({pct}%, {screen_w}x{screen_h}, at={:?}) menu band",
                    scale.at
                );
            }
        }

        // 3. Unscaled and scaled comparison for odd
        //    logical origins (including a negative one) across both cameos
        //    (step 6, phase 0) and menu bands (step 12, phase 11), both direct
        //    and inside a nested `Prim::Clip`.
        let canvas = (232, 152);
        let rects = [
            Rect::new(-2, 2, 99, 55),
            Rect::new(1, 0, 68, 52),
            Rect::new(3, 5, 110, 67),
            Rect::new(17, 11, 85, 58),
        ];
        let inner_clip = Rect::new(7, 9, 77, 43);
        let scales = [
            Scale::one(canvas),
            Scale {
                percent: 125,
                at: Point::new(0, 0),
                ui: (130, 90),
            },
            Scale {
                percent: 150,
                at: Point::new(0, 0),
                ui: (130, 90),
            },
            Scale {
                percent: 150,
                at: Point::new(-1, 3),
                ui: (130, 90),
            },
            Scale {
                percent: 175,
                at: Point::new(-1, 3),
                ui: (130, 90),
            },
            Scale {
                percent: 200,
                at: Point::new(0, 0),
                ui: (130, 90),
            },
            Scale {
                percent: 200,
                at: Point::new(-1, 3),
                ui: (130, 90),
            },
        ];
        let mut checked_boundary = false;
        for scale in scales {
            for r in rects {
                for clip in [None, Some(inner_clip)] {
                    let wrap = |inner: DrawList| {
                        let clipped = match clip {
                            Some(c) => {
                                let mut w = DrawList::new();
                                w.clipped(c, inner);
                                w
                            }
                            None => inner,
                        };
                        let mut out = DrawList::new();
                        out.scaled(scale, clipped);
                        out
                    };

                    // Cameo (step 6, phase 0)
                    let mut old_inner = DrawList::new();
                    old_inner.fill(r, colour::RAISED);
                    push_old_cameo(&mut old_inner, r, colour::PANEL);
                    let mut new_inner = DrawList::new();
                    new_inner.fill(r, colour::RAISED);
                    new_inner.hatch(r, 6, 0, colour::PANEL);

                    let old_px = p.reference(&p.quads(&wrap(old_inner)), &empty, canvas);
                    let new_px = p.reference(&p.quads(&wrap(new_inner)), &empty, canvas);
                    assert_eq!(
                        old_px, new_px,
                        "cameo {r:?} scale={} at={:?} clip={clip:?}",
                        scale.percent, scale.at
                    );

                    // Pixel boundary check: at 150%, at=(0,0), unclipped,
                    // logical (1, 0) expands to screen [1..3, 0..1], so screen
                    // pixel (2, 0) must keep hatch coverage (`colour::PANEL`).
                    if scale.percent == 150
                        && scale.at == Point::new(0, 0)
                        && r == Rect::new(1, 0, 68, 52)
                        && clip.is_none()
                    {
                        let px2_0 = 2 * 4;
                        assert_eq!(
                            &new_px[px2_0..px2_0 + 4],
                            &colour::PANEL,
                            "150% step-6 phase-0 hatch at (1, 0) must cover screen pixel (2, 0)"
                        );
                        checked_boundary = true;
                    }

                    // Menu band (step 12, phase 11)
                    let mut old_band = DrawList::new();
                    old_band.fill(r, colour::PANEL);
                    push_old_menu_rect(&mut old_band, r, colour::RAISED);
                    let mut new_band = DrawList::new();
                    new_band.fill(r, colour::PANEL);
                    new_band.hatch(r, 12, 11, colour::RAISED);

                    assert_eq!(
                        p.reference(&p.quads(&wrap(old_band)), &empty, canvas),
                        p.reference(&p.quads(&wrap(new_band)), &empty, canvas),
                        "menu rect {r:?} scale={} at={:?} clip={clip:?}",
                        scale.percent,
                        scale.at
                    );
                }
            }
        }
        assert!(checked_boundary);

        // 4. Outer `Prim::Clip` wrapping a 200% `Prim::Layer` at odd screen
        //    coordinates must also match the old diagonal lines pixel-for-pixel.
        {
            let s200 = Scale {
                percent: 200,
                at: Point::new(0, 0),
                ui: (120, 80),
            };
            let r = Rect::new(1, 0, 80, 50);
            let outer_clip = Rect::new(5, 3, 99, 61);
            let mut old_inner = DrawList::new();
            old_inner.fill(r, colour::RAISED);
            push_old_cameo(&mut old_inner, r, colour::PANEL);
            let mut old_scaled = DrawList::new();
            old_scaled.scaled(s200, old_inner);
            let mut old = DrawList::new();
            old.clipped(outer_clip, old_scaled);

            let mut new_inner = DrawList::new();
            new_inner.fill(r, colour::RAISED);
            new_inner.hatch(r, 6, 0, colour::PANEL);
            let mut new_scaled = DrawList::new();
            new_scaled.scaled(s200, new_inner);
            let mut new = DrawList::new();
            new.clipped(outer_clip, new_scaled);

            assert_eq!(
                p.reference(&p.quads(&old), &empty, (160, 100)),
                p.reference(&p.quads(&new), &empty, (160, 100)),
                "outer odd clip around 200% scaled hatch"
            );
        }

        // 5. Whole and fractional scales both keep large bands tiled.
        {
            let band = Rect::new(0, 100, 1920, 44);
            let mut old_band = DrawList::new();
            push_old_menu_band(&mut old_band, band, colour::RAISED);
            let mut new_band = DrawList::new();
            new_band.hatch(band, 12, 11, colour::RAISED);

            assert_eq!(p.quads(&old_band).len(), 7_216);
            for choice in glasnost_ui::geom::SCALES {
                let scale = Scale::fit(i32::from(choice), (5760, 3240));
                let percent = scale.percent;
                let limit = if percent % 50 == 0 { 20 } else { 125 };
                let mut scaled = DrawList::new();
                scaled.scaled(scale, new_band.clone());
                let n = p.quads(&scaled).len();
                assert!(n <= limit, "{percent}% drew {n} hatch quads");
            }
        }

        // 6. `Painter::quads_into` matches `Painter::quads` and reuses buffer
        //    capacity at actual 150% and 200% scales with nested `Prim::Clip`.
        for pct in [150, 200] {
            let scale = Scale::fit(pct, (1600, 1200));
            assert_eq!(scale.percent, pct);
            let mut inner = DrawList::new();
            inner.fill(Rect::new(0, 0, 160, 60), colour::PANEL);
            inner.hatch(Rect::new(0, 0, 160, 60), 12, 11, colour::RAISED);
            inner.text(4, 4, "Hello é?", colour::TEXT, Rect::new(0, 0, 160, 60));
            inner.text_med(4, 20, "Med é?", colour::ACCENT, Rect::new(0, 0, 160, 60));
            let mut wrapped = DrawList::new();
            wrapped.clipped(Rect::new(10, 5, 100, 40), inner);
            let mut scaled = DrawList::new();
            scaled.scaled(scale, wrapped);
            let mut buf = Vec::new();
            p.quads_into(&scaled, &mut buf);
            assert_eq!(buf, p.quads(&scaled), "quads_into parity at {pct}%");
            let cap = buf.capacity();
            p.quads_into(&scaled, &mut buf);
            assert_eq!(buf, p.quads(&scaled), "quads_into reuse at {pct}%");
            assert_eq!(buf.capacity(), cap);
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn gpu_hatches_and_fallback_glyphs_match_legacy_pixels() {
        use glasnost_render::gpu;
        use glasnost_render::offscreen::{OFFSCREEN_FORMAT, render_rgba};

        let required = std::env::var("GLASNOST_REQUIRE_GPU").is_ok_and(|v| v == "1");
        let gpu = match gpu::shared_device() {
            Ok(gpu) => gpu,
            Err(gpu::SharedGpuError::NoAdapter(e)) if !required => {
                eprintln!("skipping: {e} (set GLASNOST_REQUIRE_GPU=1 to make this fatal)");
                return;
            }
            Err(e) => panic!("device opens: {e}"),
        };
        let (device, queue) = (&gpu.device, &gpu.queue);
        let mut batch = batch2d::Batch2d::new(device, OFFSCREEN_FORMAT);
        let mut p = Painter::with_side(batch.atlas_side());
        batch.upload_atlas(queue, &mut p.atlas);
        batch.set_palettes(device, queue, &p.palettes);

        // Cross both tile seams. The legacy list spells out the expected
        // fallback in each font, with another glyph to check its advance.
        let band = Rect::new(1, 1, 111, 63);
        let cameo = Rect::new(3, 67, 81, 57);
        let (mut legacy, mut current) = nested_hatches();
        push_old_menu_rect(&mut legacy, band, colour::RAISED);
        push_old_cameo(&mut legacy, cameo, colour::PANEL);
        current.hatch(band, 12, 11, colour::RAISED);
        current.hatch(cameo, 6, 0, colour::PANEL);
        for (list, text) in [(&mut legacy, "A?Z"), (&mut current, "AéZ")] {
            list.text(13, 13, text, colour::TEXT, band);
            list.text_med(13, 77, text, colour::ACCENT, cameo);
        }

        let (w, h) = (232, 256);
        let mut quads = Vec::new();
        for (percent, clip) in [
            (100, None),
            (125, None),
            (150, None),
            (175, None),
            (200, None),
            (250, None),
            (350, None),
            (200, Some(Rect::new(9, 7, 193, 233))),
        ] {
            let scale = Scale {
                percent,
                ..Scale::one((116, 128))
            };
            let wrap = |list: &DrawList| {
                let mut scaled = DrawList::new();
                scaled.scaled(scale, list.clone());
                if let Some(rect) = clip {
                    let mut clipped = DrawList::new();
                    clipped.clipped(rect, scaled);
                    return clipped;
                }
                scaled
            };
            let want = p.reference(
                &p.quads(&wrap(&legacy)),
                &BTreeMap::new(),
                (w as i32, h as i32),
            );
            p.quads_into(&wrap(&current), &mut quads);
            if clip.is_none() {
                for width in [HATCH6_W, HATCH12_W] {
                    assert!(
                        quads.iter().any(|q| q.src[2] == width),
                        "missing {width}px tile"
                    );
                }
            }
            batch.prepare(device, queue, (w, h), &quads);
            let got = render_rgba(device, queue, w, h, |pass| batch.draw(pass));
            assert_eq!(got.len(), want.len());
            for (i, (g, e)) in got
                .as_chunks::<4>()
                .0
                .iter()
                .zip(want.as_chunks::<4>().0)
                .enumerate()
            {
                assert_eq!(
                    g,
                    e,
                    "{percent}% clip={clip:?} pixel ({}, {})",
                    i as u32 % w,
                    i as u32 / w
                );
            }
        }
    }

    #[test]
    #[ignore = "perf probe for perf/ui-app-loop"]
    fn perf_probe_painter_quads() {
        use glasnost_ui::{hud, menu};
        use std::hint::black_box;
        use std::time::Instant;

        let p = Painter::new();
        let probe = |label: &str, list: &DrawList| {
            let mut q = p.quads(list);
            let n = 200;
            let t0 = Instant::now();
            for _ in 0..n {
                black_box(p.quads(list));
            }
            let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
            println!("PERF {label}: quads={} time={us:.1} us/call", q.len());

            let capacity = q.capacity();
            let t0 = Instant::now();
            for _ in 0..n {
                p.quads_into(list, &mut q);
                black_box(&q);
            }
            let us = t0.elapsed().as_secs_f64() * 1e6 / n as f64;
            assert_eq!(q.capacity(), capacity);
            println!(
                "WARM {label}_quads_into: quads={} time={us:.1} us/call",
                q.len()
            );
        };
        for (label, size) in [
            ("menu_1024x768", (1024, 768)),
            ("menu_1920x1080", (1920, 1080)),
            ("menu_compact_393x852", (393, 852)),
        ] {
            let (list, _) = menu::view(size, "Install ready: 42 maps.", true, true, None);
            probe(label, &list);
        }

        let mut tabs = [hud::TabView::default(); hud::TABS];
        tabs[0].count = 12;
        let cameos = (0..12)
            .map(|i| hud::CameoView {
                entry: hud::Entry::Type(glasnost_sim::econ::TypeRef {
                    kind: glasnost_sim::rules::Kind::Building,
                    index: i,
                }),
                name: format!("BLDG{i:02}"),
                price: 500 + i as i32 * 100,
                darkened: i % 3 == 0,
                stage: (i == 0).then_some(27),
                ready: false,
                on_hold: false,
                queued: (i == 1).then_some(3),
                art: None,
                charge: None,
                state: None,
            })
            .collect();
        let m = hud::HudModel {
            credits: 12500,
            power: (300, 150),
            meter: [90, 0, 0],
            tabs,
            cameos,
            radar: true,
            ..Default::default()
        };
        let (hud_list, _) = hud::view(&m, (1024, 768), Some(2), None);
        probe("hud_12_placeholder_cameos", &hud_list);
    }

    #[test]
    fn hd_icon_pages_preserve_clip_phase_fall_back_and_survive_device_loss() {
        let mut p = Painter::new();
        // 4x4 physical icon for a 2x2 logical slot: distinct colours in each physical pixel.
        let mut img = image::RgbaImage::new(4, 4);
        for y in 0..4u32 {
            for x in 0..4u32 {
                img.put_pixel(
                    x,
                    y,
                    image::Rgba([(x * 60 + 20) as u8, (y * 60 + 20) as u8, 128, 255]),
                );
            }
        }
        assert!(p.add_hd_rgba_icon(999, (2, 2), &img));
        assert_eq!(p.icon_pages.len(), 1);
        assert!(p.icon_pages[0].dirty());
        p.icon_pages[0].uploaded();
        assert!(!p.icon_pages[0].dirty());
        // Device loss marks existing pages dirty for re-upload.
        p.touch_icon_pages();
        assert!(p.icon_pages[0].dirty());

        // Draw inline-clipped to the right half (x=1..2) inside a 4x4 logical canvas,
        // rendered at display factor 2 -> physical 8x8.
        let mut list = DrawList::new();
        list.sprite(999, 0, 0, 0, Rect::new(1, 0, 1, 2));
        let quads = p.quads(&list);
        assert_eq!(quads.len(), 1);
        assert!(quads[0].is_hd());
        assert_eq!(quads[0].dst, [1, 0, 1, 2]);
        assert_eq!(quads[0].full_dst, [0, 0, 2, 2]);

        let phys = p.reference_scaled(&quads, &BTreeMap::new(), (4, 4), 2, 1);
        let at = |px: usize, py: usize| -> [u8; 4] {
            let i = (py * 8 + px) * 4;
            [phys[i], phys[i + 1], phys[i + 2], phys[i + 3]]
        };
        // Clipped left half stays black; right half resolves physical columns 2 and 3 distinctly!
        assert_eq!(at(1, 0), [0, 0, 0, 255]);
        assert_eq!(at(2, 0), [140, 20, 128, 255]);
        assert_eq!(at(3, 0), [200, 20, 128, 255]);
        assert_eq!(at(2, 1), [140, 80, 128, 255]);
        assert_eq!(at(3, 1), [200, 80, 128, 255]);

        // Nested Clip + Layer preserves phase identically.
        let mut nested_inner = DrawList::new();
        nested_inner.sprite(999, 0, 0, 0, Rect::new(0, 0, 4, 4));
        let mut clipped = DrawList::new();
        clipped.clipped(Rect::new(1, 0, 1, 2), nested_inner);
        let nested_quads = p.quads(&clipped);
        assert_eq!(nested_quads[0].dst, [1, 0, 1, 2]);
        assert_eq!(nested_quads[0].full_dst, [0, 0, 2, 2]);
        let phys_nested = p.reference_scaled(&nested_quads, &BTreeMap::new(), (4, 4), 2, 1);
        assert_eq!(phys, phys_nested);

        // Filling all 3 pages (each 2048x2048) returns false on the next icon cleanly.
        let huge = image::RgbaImage::new(2048, 2048);
        let mut p_full = Painter::new();
        assert!(p_full.add_hd_rgba_icon(1, (512, 512), &huge));
        assert!(p_full.add_hd_rgba_icon(2, (512, 512), &huge));
        assert!(p_full.add_hd_rgba_icon(3, (512, 512), &huge));
        assert_eq!(p_full.icon_pages.len(), 3);
        assert!(!p_full.add_hd_rgba_icon(4, (512, 512), &huge));
    }
}
