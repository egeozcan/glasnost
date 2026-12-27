//! Shroud and fog cover pieces (S-0110) and the light-alpha values they
//! set (S-0104 claim 15).
//!
//! A cover piece is not painted: its pixels change the light-alpha value of
//! the screen pixels under it, and every drawing shaded through S-0104
//! claim 15 reads the resulting value ([`crate::compose::Paint::Lit`]).
//! [`light_alpha`] builds a view's light-alpha values from the pieces of
//! the cells in view, in the observable order of S-0110 (*State and
//! ordering*): cells by increasing *x* + *y*, each cell's shroud piece then
//! its fog piece, then the light-glow images.
//!
//! The pieces follow the explored and seen states at the time of the drawn
//! frame (claim 9); the caller gives them per cell ([`Cover`]), read from
//! the simulation (S-0409 owns the states). Fog of war is always off in
//! skirmish (S-0409 claim 19, S-0412 claim 1), so the fog rules here are
//! the deferred ones of claims 3 and 4; no skirmish reaches them.

use std::sync::Arc;

use glasnost_fmt::image::IndexedImage;
use glasnost_fmt::shp::Shp;

use crate::light::DEFAULT_LIGHT_ALPHA;
use crate::projection::{TERRAIN_LIFT, cell_top};

/// Number of cover pieces (image frames 0 … 46).
pub const PIECES: usize = 47; // spec: S-0110 Constants (cover pieces: 47)

/// The piece of a cell that is fully covered.
pub const FULL_COVER: u8 = 15; // spec: S-0110 Constants (full-cover piece 15)

/// The shroud index that leaves the light-alpha value unchanged.
pub const SHROUD_TRANSPARENT: u8 = 254; // spec: S-0110 Constants (shroud transparent index 254)

/// The fog index that leaves the light-alpha value unchanged, and the
/// first fog index that is ignored is one above it.
pub const FOG_NEUTRAL: i32 = 127; // spec: S-0110 Constants (fog neutral index 127; 128 … 255 ignored)

/// The glow value of a factor 1.0.
pub const GLOW_SCALE: i32 = 127; // spec: S-0110 Constants (glow scale 127)

/// Width of a cell's canvas in pixels.
pub const CANVAS_WIDTH: i32 = 60; // spec: S-0110 Constants (canvas 60 × 30)

/// Height of a cell's canvas in pixels.
pub const CANVAS_HEIGHT: i32 = 30; // spec: S-0110 Constants (canvas 60 × 30)

/// How far left of the cell's top corner the canvas starts.
pub const CANVAS_SHIFT: i32 = 30; // spec: S-0110 Constants (canvas shift 30 pixels left)

/// The switch of S-0110.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShroudQuirks {
    /// `quirks.shroud_on_flat_grid` (claim 7, Edge cases): the pieces lie
    /// on the height-0 grid. Off: each canvas is placed at its cell's top
    /// corner at the cell's own terrain height. The switch also governs
    /// claim 8's point test, which is the simulation's
    /// (`econ::shroud::point_shrouded`) and keeps the on state there, so
    /// the simulation's `quirks.shroud_negative_odd_pair` always applies.
    pub shroud_on_flat_grid: bool,
}

impl Default for ShroudQuirks {
    fn default() -> Self {
        // spec: S-0110 Edge cases (quirks.shroud_on_flat_grid default on)
        Self {
            shroud_on_flat_grid: true,
        }
    }
}

impl ShroudQuirks {
    /// The switches by name.
    pub fn named(&self) -> [(&'static str, bool); 1] {
        [("shroud_on_flat_grid", self.shroud_on_flat_grid)]
    }
}

/// Which map neighbours of a cell are covered (S-0110 Terms): for the
/// shroud, not explored; for the fog, not seen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Covered {
    /// (x, y − 1).
    pub n: bool,
    /// (x + 1, y).
    pub e: bool,
    /// (x, y + 1).
    pub s: bool,
    /// (x − 1, y).
    pub w: bool,
    /// (x − 1, y − 1).
    pub nw: bool,
    /// (x + 1, y − 1).
    pub ne: bool,
    /// (x + 1, y + 1).
    pub se: bool,
    /// (x − 1, y + 1).
    pub sw: bool,
}

impl Covered {
    /// The neighbours of cell (x, y) for which `covered(x, y)` holds.
    pub fn of(x: i32, y: i32, covered: impl Fn(i32, i32) -> bool) -> Self {
        // spec: S-0110 Terms (map neighbours: N (x, y − 1), E (x + 1, y), S (x, y + 1), W (x − 1, y),
        // NW (x − 1, y − 1), NE (x + 1, y − 1), SE (x + 1, y + 1), SW (x − 1, y + 1))
        Self {
            n: covered(x, y - 1),
            e: covered(x + 1, y),
            s: covered(x, y + 1),
            w: covered(x - 1, y),
            nw: covered(x - 1, y - 1),
            ne: covered(x + 1, y - 1),
            se: covered(x + 1, y + 1),
            sw: covered(x - 1, y + 1),
        }
    }
}

/// Bits of a reduced set, for table T1.
const N: u8 = 1;
const E: u8 = 2;
const S: u8 = 4;
const W: u8 = 8;
const NW: u8 = 16;
const NE: u8 = 32;
const SE: u8 = 64;
const SW: u8 = 128;

/// Table T1: the piece of each reduced set that holds a corner neighbour.
// spec: S-0110 T1 (pieces for reduced sets that contain a corner neighbour)
const T1: [(u8, u8); 31] = [
    (N | SE, 16),
    (E | SW, 17),
    (N | E | SW, 18),
    (S | NW, 19),
    (E | S | NW, 20),
    (W | NE, 21),
    (N | W | SE, 22),
    (S | W | NE, 23),
    (N | SW, 24),
    (E | NW, 25),
    (S | NE, 26),
    (W | SE, 27),
    (N | SE | SW, 28),
    (E | NW | SW, 29),
    (S | NW | NE, 30),
    (W | NE | SE, 31),
    (NW, 32),
    (NE, 33),
    (SE, 34),
    (SW, 35),
    (NW | NE, 36),
    (NE | SE, 37),
    (SE | SW, 38),
    (NW | SW, 39),
    (NW | NE | SE, 40),
    (NE | SE | SW, 41),
    (NW | SE | SW, 42),
    (NW | NE | SW, 43),
    (NW | SE, 44),
    (NE | SW, 45),
    (NW | NE | SE | SW, 46),
];

/// Precomputed lookup table mapping any 8-bit raw neighbour mask
/// (`N | E<<1 | S<<2 | W<<3 | NW<<4 | NE<<5 | SE<<6 | SW<<7`) directly to
/// its S-0110 claim 2 cover piece (0 … 46), replacing the runtime linear
/// search over [`T1`].
// spec: S-0110 claim 2, T1
const PIECE_LUT: [u8; 256] = {
    let mut lut = [0u8; 256];
    let mut raw = 0usize;
    while raw < 256 {
        let m = raw as u8;
        let n = m & N != 0;
        let e = m & E != 0;
        let s = m & S != 0;
        let w = m & W != 0;
        let mut set = m & 0x0F;
        if (m & NW != 0) && !n && !w {
            set |= NW;
        }
        if (m & NE != 0) && !n && !e {
            set |= NE;
        }
        if (m & SE != 0) && !s && !e {
            set |= SE;
        }
        if (m & SW != 0) && !s && !w {
            set |= SW;
        }
        if set & 0xF0 == 0 {
            lut[raw] = set;
        } else {
            let mut k = 0;
            let mut found = 0;
            while k < T1.len() {
                if T1[k].0 == set {
                    found = T1[k].1;
                    break;
                }
                k += 1;
            }
            lut[raw] = found;
        }
        raw += 1;
    }
    lut
};

/// The piece for a set of covered neighbours (S-0110 claim 2).
#[inline]
pub fn piece(c: Covered) -> u8 {
    // spec: S-0110 claim 2 (the reduced set: the covered sides, and each covered corner neither of
    // whose two adjacent sides is covered; sides-only sum 1·[N] + 2·[E] + 4·[S] + 8·[W], else T1)
    let raw = u8::from(c.n)
        | (u8::from(c.e) << 1)
        | (u8::from(c.s) << 2)
        | (u8::from(c.w) << 3)
        | (u8::from(c.nw) << 4)
        | (u8::from(c.ne) << 5)
        | (u8::from(c.se) << 6)
        | (u8::from(c.sw) << 7);
    PIECE_LUT[usize::from(raw)]
}

/// The piece of a cell (S-0110 claims 1 and 4): 15 when the cell itself is
/// covered (not explored, or not seen), else the piece of claim 2 for its
/// covered neighbours.
pub fn cell_piece(own_covered: bool, neighbours: Covered) -> u8 {
    if own_covered {
        // spec: S-0110 claim 1 (a cell that is not explored gets piece 15); claim 4 (fog: not seen)
        FULL_COVER
    } else {
        piece(neighbours)
    }
}

/// F1, shroud: the light-alpha value after a shroud pixel of index `v`.
pub fn shroud_pixel(a: u8, v: u8) -> u8 {
    // spec: S-0110 F1 (shroud: a′ = v if v ≠ 254, else a)
    if v == SHROUD_TRANSPARENT { a } else { v }
}

/// F1, fog: the light-alpha value after a fog pixel of index `v`.
pub fn fog_pixel(a: u8, v: u8) -> u8 {
    // spec: S-0110 F1 (fog: a′ = max(0, a + v − 127) if v < 128, else a)
    if i32::from(v) <= FOG_NEUTRAL {
        (i32::from(a) + i32::from(v) - FOG_NEUTRAL).max(0) as u8
    } else {
        a
    }
}

/// F1, glow (claim 6): the light-alpha value after a glow pixel `g`.
pub fn glow_pixel(a: u8, g: u8) -> u8 {
    // spec: S-0110 F1, claim 6 (glow: a′ = min(255, ⌊a·g / 127⌋))
    (i32::from(a) * i32::from(g) / GLOW_SCALE).min(255) as u8
}

/// One image frame of a cover sprite: the pixels of its own rectangle and
/// the rectangle's position on the sprite's canvas.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CoverFrame {
    // Shared by the drawing and its snapshot. Replacing a frame leaves
    // the previous pixels available for an exact comparison.
    /// The frame's rectangle (palette indices, all of them meaningful:
    /// index 0 is a value, not transparency).
    image: Arc<IndexedImage>,
    /// Left edge of the rectangle inside the cell's canvas.
    pub x: i32,
    /// Top edge of the rectangle inside the cell's canvas.
    pub y: i32,
    /// Precomputed: every pixel in the frame is [`SHROUD_TRANSPARENT`], so
    /// applying it as a shroud piece changes no pixel.
    shroud_noop: bool,
    /// Applying the frame to the starting light leaves every pixel at 127.
    /// An actual write of 127 may still replace an earlier cover's value.
    shroud_default: bool,
    /// Precomputed: every pixel in the frame is ≥ [`FOG_NEUTRAL`], so
    /// applying it as a fog piece changes no pixel.
    fog_noop: bool,
}

impl CoverFrame {
    /// Creates a cover frame and precomputes which cover operations it leaves unchanged.
    pub fn new(image: IndexedImage, x: i32, y: i32) -> Self {
        // spec: S-0110 claim 5. Only index 254 preserves every incoming
        // shroud value. Fog indices at or above 127 leave it unchanged.
        let pixels = image.pixels();
        let shroud_noop = pixels.iter().all(|&v| v == SHROUD_TRANSPARENT);
        let shroud_default = shroud_noop
            || pixels
                .iter()
                .all(|&v| v == SHROUD_TRANSPARENT || i32::from(v) == DEFAULT_LIGHT_ALPHA);
        let fog_noop = pixels.iter().all(|&v| i32::from(v) >= FOG_NEUTRAL);
        Self {
            image: Arc::new(image),
            x,
            y,
            shroud_noop,
            shroud_default,
            fog_noop,
        }
    }

    /// The frame's decoded indexed image.
    #[inline]
    pub fn image(&self) -> &IndexedImage {
        &self.image
    }

    /// Replaces the frame's image and recomputes its precomputed flags.
    pub fn set_image(&mut self, image: IndexedImage) {
        *self = Self::new(image, self.x, self.y);
    }

    /// Whether applying this frame as a shroud piece changes no pixel.
    #[inline]
    pub fn is_shroud_noop(&self) -> bool {
        self.shroud_noop
    }

    /// Whether a shroud piece preserves an initially uniform default
    /// light buffer. This permits writing 127 as well as transparency.
    pub fn preserves_default_shroud(&self) -> bool {
        self.shroud_default
    }

    /// Whether applying this frame as a fog piece changes no pixel.
    #[inline]
    pub fn is_fog_noop(&self) -> bool {
        self.fog_noop
    }
}

/// The shroud sprite or the fog sprite (S-0110 claim 3).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoverSprite {
    /// Image frames in order; `None` for an empty or undecodable frame.
    pub frames: Vec<Option<CoverFrame>>,
}

impl CoverSprite {
    /// The frames of a sprite file.
    pub fn from_shp(shp: &Shp<'_>) -> Self {
        let frames = (0..shp.frames.len())
            .map(|i| {
                let f = shp.frames[i];
                let image = shp.decode_frame(i).ok()?;
                (image.width() > 0 && image.height() > 0)
                    .then(|| CoverFrame::new(image, i32::from(f.x), i32::from(f.y)))
            })
            .collect();
        Self { frames }
    }

    /// Image frame `i`, if the sprite has it (Import mapping: an image frame
    /// index the sprite does not have draws nothing).
    pub fn frame(&self, i: u8) -> Option<&CoverFrame> {
        self.frames.get(usize::from(i))?.as_ref()
    }
}

/// The covers of one cell in a drawn frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cover {
    /// The cell.
    pub cell: (i32, i32),
    /// The cell's terrain height level (used only with
    /// `quirks.shroud_on_flat_grid` off).
    pub level: i32,
    /// The shroud piece (claim 1).
    pub shroud: u8,
    /// The fog piece (claim 4), when fog of war is on and the local
    /// player's house is not defeated.
    pub fog: Option<u8>,
}

/// The world pixel of the top-left corner of a cell's canvas (S-0110 F2,
/// claim 7; with `quirks.shroud_on_flat_grid` off, at the cell's own
/// terrain height).
pub fn canvas_origin(cell: (i32, i32), level: i32, q: &ShroudQuirks) -> (i32, i32) {
    let (px, py) = cell_top(cell.0, cell.1);
    // spec: S-0110 F2 (the canvas spans P_x − 30 … P_x + 29 and P_y … P_y + 29, P at height 0)
    let lift = if q.shroud_on_flat_grid {
        0
    } else {
        // spec: S-0110 Edge cases (quirks.shroud_on_flat_grid off: the top corner at the cell's own
        // terrain height, S-0101 claim 4)
        TERRAIN_LIFT * level
    };
    (px - CANVAS_SHIFT, py - lift)
}

/// Whether a cell's canvas meets a view at world pixel `origin` of `size`.
pub fn canvas_in_view(
    cell: (i32, i32),
    level: i32,
    origin: (i32, i32),
    size: (u32, u32),
    q: &ShroudQuirks,
) -> bool {
    let (l, t) = canvas_origin(cell, level, q);
    let (r, b) = (l + CANVAS_WIDTH, t + CANVAS_HEIGHT);
    r > origin.0 && b > origin.1 && l < origin.0 + size.0 as i32 && t < origin.1 + size.1 as i32
}

/// Which sprites the covers take their pieces from (S-0110 claim 3).
#[derive(Clone, Copy, Debug)]
pub struct Sprites<'a> {
    /// The shroud sprite, if the data has it.
    pub shroud: Option<&'a CoverSprite>,
    /// The fog sprite, if the data has it.
    pub fog: Option<&'a CoverSprite>,
    /// Whether fog of war is on (never in skirmish).
    pub fog_of_war: bool,
}

/// A light-glow image placed in world pixels (claim 6).
#[derive(Clone, Copy, Debug)]
pub struct Glow<'a> {
    /// Its image frame's rectangle; every pixel takes part.
    pub image: &'a IndexedImage,
    /// World pixel of the rectangle's top-left corner.
    pub x: i32,
    /// World pixel of the rectangle's top-left corner.
    pub y: i32,
}

/// The view and the part being updated, both in widened world coordinates.
/// The right and bottom edges are exclusive.
struct AlphaView {
    origin: (i64, i64),
    stride: usize,
    left: i64,
    top: i64,
    right: i64,
    bottom: i64,
}

/// Applies one cover frame of a cell whose canvas has its top-left corner
/// at world pixel `canvas`, clipped to `view`'s sub-rectangle, with the
/// pixel rule `f`.
fn apply_frame(
    a: &mut [u8],
    view: &AlphaView,
    canvas: (i64, i64),
    frame: &CoverFrame,
    f: impl Fn(u8, u8) -> u8,
) {
    let (cl, ct) = canvas;
    let (fw, fh) = (
        i64::from(frame.image.width()),
        i64::from(frame.image.height()),
    );
    let (fx, fy) = (i64::from(frame.x), i64::from(frame.y));
    // spec: S-0110 claims 5 and 7. A pixel must be in the frame, its
    // 60 × 30 canvas and the part of the view being recomputed.
    let x0 = fx.max(0).max(view.left - cl);
    let y0 = fy.max(0).max(view.top - ct);
    let x1 = (fx + fw).min(i64::from(CANVAS_WIDTH)).min(view.right - cl);
    let y1 = (fy + fh)
        .min(i64::from(CANVAS_HEIGHT))
        .min(view.bottom - ct);
    if x0 >= x1 || y0 >= y1 {
        return;
    }
    let n = (x1 - x0) as usize;
    let px = frame.image.pixels();
    for cy in y0..y1 {
        let vy = ct + cy - view.origin.1;
        let src = (cy - fy) as usize * fw as usize + (x0 - fx) as usize;
        let dst = vy as usize * view.stride + (cl + x0 - view.origin.0) as usize;
        for (d, &v) in a[dst..dst + n].iter_mut().zip(&px[src..src + n]) {
            *d = f(*d, v);
        }
    }
}

/// Recomputes the light-alpha values of the view sub-rectangle `rect`
/// (`[x, y, width, height]` in view pixels) in place inside `a` (which holds
/// the full view of `size` at world pixel `origin`, row by row).
/// Supply `covers` and `glows` in the order required by [`light_alpha`].
#[allow(clippy::too_many_arguments)]
pub fn light_alpha_rect_into(
    a: &mut [u8],
    origin: (i32, i32),
    size: (u32, u32),
    rect: [u32; 4],
    covers: &[Cover],
    sprites: Sprites<'_>,
    glows: &[Glow<'_>],
    q: &ShroudQuirks,
) {
    light_alpha_rect_inner(a, origin, size, rect, true, covers, sprites, glows, q);
}

/// Recomputes the full view's light-alpha values in place inside `a` (which
/// must have length `size.0 * size.1`), reusing the allocation.
/// Supply `covers` and `glows` in the order required by [`light_alpha`].
pub fn light_alpha_into(
    a: &mut [u8],
    origin: (i32, i32),
    size: (u32, u32),
    covers: &[Cover],
    sprites: Sprites<'_>,
    glows: &[Glow<'_>],
    q: &ShroudQuirks,
) {
    light_alpha_rect_inner(
        a,
        origin,
        size,
        [0, 0, size.0, size.1],
        true,
        covers,
        sprites,
        glows,
        q,
    );
}

#[allow(clippy::too_many_arguments)]
fn light_alpha_rect_inner(
    a: &mut [u8],
    origin: (i32, i32),
    size: (u32, u32),
    rect: [u32; 4],
    reset: bool,
    covers: &[Cover],
    sprites: Sprites<'_>,
    glows: &[Glow<'_>],
    q: &ShroudQuirks,
) {
    let (w, h) = (i64::from(size.0), i64::from(size.1));
    if (size.0 as usize).checked_mul(size.1 as usize) != Some(a.len()) {
        return;
    }
    let vx0 = i64::from(rect[0]).min(w);
    let vy0 = i64::from(rect[1]).min(h);
    let vx1 = (vx0 + i64::from(rect[2])).min(w);
    let vy1 = (vy0 + i64::from(rect[3])).min(h);
    if vx0 >= vx1 || vy0 >= vy1 {
        return;
    }
    if reset {
        // spec: S-0110 claim 5 (the value is 127 before any cover or glow acts in a drawn frame)
        if vx0 == 0 && vy0 == 0 && vx1 == w && vy1 == h {
            a.fill(DEFAULT_LIGHT_ALPHA as u8);
        } else {
            let rw = (vx1 - vx0) as usize;
            for vy in vy0..vy1 {
                let dst = vy as usize * w as usize + vx0 as usize;
                a[dst..dst + rw].fill(DEFAULT_LIGHT_ALPHA as u8);
            }
        }
    }
    // spec: S-0110 claim 3 (fog off: shroud pieces from the shroud sprite; fog on: both covers from
    // the fog sprite)
    let shroud_sprite = if sprites.fog_of_war {
        sprites.fog
    } else {
        sprites.shroud
    };
    let origin = (i64::from(origin.0), i64::from(origin.1));
    let view = AlphaView {
        origin,
        stride: w as usize,
        left: origin.0 + vx0,
        top: origin.1 + vy0,
        right: origin.0 + vx1,
        bottom: origin.1 + vy1,
    };
    for c in covers {
        let (cl, ct) = canvas_origin(c.cell, c.level, q);
        let (cl, ct) = (i64::from(cl), i64::from(ct));
        if q.shroud_on_flat_grid && ct >= view.bottom {
            // Covers are ordered by increasing x + y, so the top never decreases.
            break;
        }
        if cl + i64::from(CANVAS_WIDTH) <= view.left
            || cl >= view.right
            || ct + i64::from(CANVAS_HEIGHT) <= view.top
            || ct >= view.bottom
        {
            continue;
        }
        // spec: S-0110 State and ordering (S_i then F_i per cell, cells by increasing x + y)
        if let Some(frame) = shroud_sprite.and_then(|s| s.frame(c.shroud))
            && !frame.shroud_noop
        {
            apply_frame(a, &view, (cl, ct), frame, shroud_pixel);
        }
        if let Some(fog) = c.fog
            && let Some(frame) = sprites.fog.and_then(|s| s.frame(fog))
            && !frame.fog_noop
        {
            apply_frame(a, &view, (cl, ct), frame, fog_pixel);
        }
    }
    for g in glows {
        let (gw, gh) = (i64::from(g.image.width()), i64::from(g.image.height()));
        let px = g.image.pixels();
        // design: perf (#550): only the glow's rows and columns in the sub-rect are walked, in order
        let dx = i64::from(g.x) - origin.0;
        let dy = i64::from(g.y) - origin.1;
        let gx0 = (vx0 - dx).clamp(0, gw);
        let gx1 = (vx1 - dx).clamp(0, gw);
        let gy0 = (vy0 - dy).clamp(0, gh);
        let gy1 = (vy1 - dy).clamp(0, gh);
        if gx0 >= gx1 || gy0 >= gy1 {
            continue;
        }
        let n = (gx1 - gx0) as usize;
        let vx_start = (dx + gx0) as usize;
        let src_x = gx0 as usize;
        let w_usize = w as usize;
        let gw_usize = gw as usize;
        for gy in gy0..gy1 {
            let vy = (gy + dy) as usize;
            let dst = vy * w_usize + vx_start;
            let src = (gy as usize) * gw_usize + src_x;
            // spec: S-0110 claim 6 (every pixel of the glow's rectangle in the view takes part;
            // no index is skipped)
            for (d, &v) in a[dst..dst + n].iter_mut().zip(&px[src..src + n]) {
                *d = glow_pixel(*d, v);
            }
        }
    }
}

/// The light-alpha values of a view at world pixel `origin` of `size`,
/// row by row, after the covers and glows of one drawn frame.
///
/// Supply `covers` by increasing cell *x* + *y*. Each pixel starts at 127
/// and receives shroud then fog for each cell (S-0110 claims 5, 7 and 10).
/// Supply `glows` in the order their objects entered play, earliest first,
/// preserving the saved order after a load. They act in that order after
/// all covers (S-0110 claims 6, 11 and 12). The same order applies to
/// [`light_alpha_into`] and [`light_alpha_rect_into`].
pub fn light_alpha(
    origin: (i32, i32),
    size: (u32, u32),
    covers: &[Cover],
    sprites: Sprites<'_>,
    glows: &[Glow<'_>],
    q: &ShroudQuirks,
) -> Vec<u8> {
    let Some(n) = (size.0 as usize)
        .checked_mul(size.1 as usize)
        .filter(|&n| n <= i32::MAX as usize)
    else {
        return Vec::new();
    };
    // spec: S-0110 claim 5 (the value is 127 before any cover or glow acts in a drawn frame)
    let mut a = vec![DEFAULT_LIGHT_ALPHA as u8; n];
    light_alpha_rect_inner(
        &mut a,
        origin,
        size,
        [0, 0, size.0, size.1],
        false,
        covers,
        sprites,
        glows,
        q,
    );
    a
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sides(n: bool, e: bool, s: bool, w: bool) -> Covered {
        Covered {
            n,
            e,
            s,
            w,
            ..Covered::default()
        }
    }

    /// spec: S-0110 claim 2 (sides only: 1·[N] + 2·[E] + 4·[S] + 8·[W]; empty 0, all four 15)
    #[test]
    fn side_pieces_are_the_sum() {
        assert_eq!(piece(Covered::default()), 0);
        assert_eq!(piece(sides(true, false, false, false)), 1);
        assert_eq!(piece(sides(false, true, false, false)), 2);
        assert_eq!(piece(sides(false, false, true, false)), 4);
        assert_eq!(piece(sides(false, false, false, true)), 8);
        assert_eq!(piece(sides(true, true, true, true)), 15);
        assert_eq!(piece(sides(true, false, true, false)), 5);
    }

    /// spec: S-0110 claim 2 (a covered corner counts only when neither adjacent side is covered),
    /// T1
    #[test]
    fn corners_reduce_and_use_t1() {
        let all = Covered {
            n: true,
            e: true,
            s: true,
            w: true,
            nw: true,
            ne: true,
            se: true,
            sw: true,
        };
        assert_eq!(piece(all), 15);
        let corners = Covered {
            nw: true,
            ne: true,
            se: true,
            sw: true,
            ..Covered::default()
        };
        assert_eq!(piece(corners), 46);
        // N with SE: SE's sides S and E are clear, so it stays: 16.
        let c = Covered {
            n: true,
            se: true,
            ..Covered::default()
        };
        assert_eq!(piece(c), 16);
        // N with NE: NE's side N is covered, so NE drops out: piece 1.
        let c = Covered {
            n: true,
            ne: true,
            ..Covered::default()
        };
        assert_eq!(piece(c), 1);
        let c = Covered {
            w: true,
            ne: true,
            se: true,
            ..Covered::default()
        };
        assert_eq!(piece(c), 31);
    }

    /// spec: S-0110 claim 2 (the 256 sets reduce to 47 distinct sets with 47 different pieces
    /// 0 … 46)
    #[test]
    fn every_set_gives_one_of_47_pieces() {
        let mut seen = std::collections::BTreeSet::new();
        for m in 0..=255u8 {
            let b = |i: u8| m & (1 << i) != 0;
            let c = Covered {
                n: b(0),
                e: b(1),
                s: b(2),
                w: b(3),
                nw: b(4),
                ne: b(5),
                se: b(6),
                sw: b(7),
            };
            seen.insert(piece(c));
        }
        assert_eq!(seen.len(), PIECES);
        assert_eq!(seen.iter().copied().max(), Some(46));
    }

    /// spec: S-0110 claim 1 (a cell that is not explored gets piece 15, whatever its neighbours)
    #[test]
    fn covered_cell_is_full_cover() {
        assert_eq!(cell_piece(true, Covered::default()), FULL_COVER);
        assert_eq!(cell_piece(false, sides(true, true, false, false)), 3);
    }

    /// spec: S-0110 F1 (shroud sets v except 254; fog adds v − 127 below 128, floored at 0;
    /// glow ⌊a·g/127⌋ capped at 255)
    #[test]
    fn pixel_rules() {
        assert_eq!(shroud_pixel(127, 0), 0);
        assert_eq!(shroud_pixel(127, 64), 64);
        assert_eq!(shroud_pixel(90, 254), 90);
        assert_eq!(shroud_pixel(90, 255), 255);
        assert_eq!(fog_pixel(127, 127), 127);
        assert_eq!(fog_pixel(127, 100), 100);
        assert_eq!(fog_pixel(20, 100), 0);
        assert_eq!(fog_pixel(60, 128), 60);
        assert_eq!(fog_pixel(60, 255), 60);
        assert_eq!(glow_pixel(127, 254), 254);
        assert_eq!(glow_pixel(200, 255), 255);
        assert_eq!(glow_pixel(0, 255), 0);
        assert_eq!(glow_pixel(64, 127), 64);
        assert_eq!(glow_pixel(100, 64), 50);
    }

    fn uniform_sprite(v: u8, w: u32, h: u32, x: i32, y: i32) -> CoverSprite {
        CoverSprite {
            frames: (0..PIECES)
                .map(|_| {
                    Some(CoverFrame::new(
                        IndexedImage::new(w, h, vec![v; (w * h) as usize]).unwrap(),
                        x,
                        y,
                    ))
                })
                .collect(),
        }
    }

    fn sprites(s: &CoverSprite) -> Sprites<'_> {
        Sprites {
            shroud: Some(s),
            fog: None,
            fog_of_war: false,
        }
    }

    /// spec: S-0110 claims 5 and 7, F2 (a piece sets the values of its canvas, P_x − 30 … P_x + 29
    /// by P_y … P_y + 29 at height 0; elsewhere the value stays 127)
    #[test]
    fn canvas_placement_on_the_flat_grid() {
        let s = uniform_sprite(64, 60, 30, 0, 0);
        let q = ShroudQuirks::default();
        // Cell (2, 1), level 4: top corner (30, 45) at height 0 whatever its level.
        let cover = Cover {
            cell: (2, 1),
            level: 4,
            shroud: 15,
            fog: None,
        };
        let a = light_alpha((0, 40), (100, 40), &[cover], sprites(&s), &[], &q);
        let at = |x: i32, y: i32| a[((y - 40) * 100 + x) as usize];
        assert_eq!(at(0, 45), 64);
        assert_eq!(at(59, 74), 64);
        assert_eq!(at(60, 45), 127);
        assert_eq!(at(0, 44), 127);
        assert_eq!(at(10, 74), 64);
        // Off: the canvas moves up by 15 per level (S-0110 Edge cases).
        let off = ShroudQuirks {
            shroud_on_flat_grid: false,
        };
        let a = light_alpha((0, 0), (100, 80), &[cover], sprites(&s), &[], &off);
        let at = |x: i32, y: i32| a[(y * 100 + x) as usize];
        // The canvas now spans rows 45 − 60 … 74 − 60, that is −15 … 14.
        assert_eq!(at(0, 0), 64);
        assert_eq!(at(59, 14), 64);
        assert_eq!(at(0, 15), 127);
        assert_eq!(at(0, 45), 127);
    }

    /// spec: S-0110 claim 7 (frame pixels outside the 60 × 30 canvas are not applied); claim 5
    /// (pixels outside the frame's own rectangle are not touched)
    #[test]
    fn frame_rectangle_and_canvas_clip() {
        // A 10 × 6 frame at (25, 12) inside the canvas.
        let small = uniform_sprite(64, 10, 6, 25, 12);
        let q = ShroudQuirks::default();
        let cover = Cover {
            cell: (0, 0),
            level: 0,
            shroud: 0,
            fog: None,
        };
        let a = light_alpha((-30, 0), (60, 30), &[cover], sprites(&small), &[], &q);
        let at = |x: i32, y: i32| a[(y * 60 + x) as usize];
        assert_eq!(at(25, 12), 64);
        assert_eq!(at(34, 17), 64);
        assert_eq!(at(24, 12), 127);
        assert_eq!(at(35, 17), 127);
        assert_eq!(at(25, 18), 127);
        // A 90 × 60 frame at (−10, −10): only its part inside the canvas acts.
        let big = uniform_sprite(0, 90, 60, -10, -10);
        let a = light_alpha((-60, -10), (120, 60), &[cover], sprites(&big), &[], &q);
        let at = |x: i32, y: i32| a[((y + 10) * 120 + x + 60) as usize];
        assert_eq!(at(-30, 0), 0);
        assert_eq!(at(29, 29), 0);
        assert_eq!(at(-31, 0), 127);
        assert_eq!(at(30, 0), 127);
        assert_eq!(at(0, -1), 127);
        assert_eq!(at(0, 30), 127);
    }

    /// spec: S-0110 claim 10, State and ordering (in the 30 × 15 overlap, the lower cell's shroud
    /// pixel sets the value unless it is 254, which keeps the upper cell's)
    #[test]
    fn lower_cell_wins_the_overlap() {
        let q = ShroudQuirks::default();
        let mut s = uniform_sprite(127, 60, 30, 0, 0);
        s.frames[15] = uniform_sprite(64, 60, 30, 0, 0).frames[15].clone();
        let upper = Cover {
            cell: (0, 0),
            level: 0,
            shroud: 15,
            fog: None,
        };
        let lower = Cover {
            cell: (1, 0),
            level: 0,
            shroud: 0,
            fog: None,
        };
        // Overlap: x 0 … 29, y 15 … 29.
        let a = light_alpha((-30, 0), (120, 45), &[upper, lower], sprites(&s), &[], &q);
        let at = |x: i32, y: i32| a[(y * 120 + x + 30) as usize];
        assert_eq!(at(0, 15), 127);
        assert_eq!(at(29, 29), 127);
        assert_eq!(at(-30, 15), 64);
        assert_eq!(at(0, 14), 64);
        // A transparent lower piece keeps the upper cell's value.
        let mut t = s.clone();
        t.frames[0] = uniform_sprite(254, 60, 30, 0, 0).frames[0].clone();
        let a = light_alpha((-30, 0), (120, 45), &[upper, lower], sprites(&t), &[], &q);
        let at = |x: i32, y: i32| a[(y * 120 + x + 30) as usize];
        assert_eq!(at(0, 15), 64);
        assert_eq!(at(30, 15), 127);
    }

    /// spec: S-0110 claims 3 and 4, State and ordering (fog on: both covers from the fog sprite,
    /// the fog piece acting on the value its cell's shroud piece produced)
    #[test]
    fn fog_acts_after_its_shroud_piece() {
        let q = ShroudQuirks::default();
        let shroud = uniform_sprite(0, 60, 30, 0, 0);
        let fog = uniform_sprite(100, 60, 30, 0, 0);
        let cover = Cover {
            cell: (0, 0),
            level: 0,
            shroud: 0,
            fog: Some(15),
        };
        // Fog of war on: the shroud piece comes from the fog sprite (100), then fog 100 − 127.
        let on = Sprites {
            shroud: Some(&shroud),
            fog: Some(&fog),
            fog_of_war: true,
        };
        let a = light_alpha((-30, 0), (60, 30), &[cover], on, &[], &q);
        assert_eq!(a[0], 73);
    }

    /// spec: S-0110 claim 6 (glows scale the covered value, after every cover; a value of 0 stays
    /// black)
    #[test]
    fn glow_scales_the_covered_value() {
        let q = ShroudQuirks::default();
        let s = uniform_sprite(64, 60, 30, 0, 0);
        let img = IndexedImage::new(2, 1, vec![254, 0]).unwrap();
        let cover = Cover {
            cell: (0, 0),
            level: 0,
            shroud: 3,
            fog: None,
        };
        let glow = Glow {
            image: &img,
            x: 0,
            y: 0,
        };
        let a = light_alpha((-30, 0), (60, 30), &[cover], sprites(&s), &[glow], &q);
        assert_eq!(a[30], 128);
        assert_eq!(a[31], 0);
        let black = uniform_sprite(0, 60, 30, 0, 0);
        let a = light_alpha((-30, 0), (60, 30), &[cover], sprites(&black), &[glow], &q);
        assert_eq!(a[30], 0);
    }

    /// design: perf (#550): glows reaching past each edge of the view, or
    /// wholly outside it, give the values the whole glow walked pixel by
    /// pixel gives (spec: S-0110 claim 6: every pixel of the glow's
    /// rectangle in the view takes part, in glow order).
    #[test]
    fn glows_past_the_edges_give_the_values_of_every_pixel() {
        let q = ShroudQuirks::default();
        let img = IndexedImage::new(17, 11, (0..17 * 11).map(|i| (i * 37 % 256) as u8).collect())
            .unwrap();
        let (origin, size) = ((5, -3), (23u32, 14u32));
        let (w, h) = (size.0 as i32, size.1 as i32);
        let places = [
            (0, 0),
            (-8, -10),
            (20, 8),
            (-20, 2),
            (5, -3),
            (40, 40),
            (-30, -30),
            (12, -12),
            (6, 6),
        ];
        let glows: Vec<Glow<'_>> = places
            .iter()
            .map(|&(x, y)| Glow { image: &img, x, y })
            .collect();
        let got = light_alpha(origin, size, &[], sprites_none(), &glows, &q);
        let mut want = vec![DEFAULT_LIGHT_ALPHA as u8; (w * h) as usize];
        for g in &glows {
            for gy in 0..11 {
                for gx in 0..17 {
                    let (vx, vy) = (g.x + gx - origin.0, g.y + gy - origin.1);
                    if (0..w).contains(&vx) && (0..h).contains(&vy) {
                        let i = (vy * w + vx) as usize;
                        want[i] = glow_pixel(want[i], img.pixels()[(gy * 17 + gx) as usize]);
                    }
                }
            }
        }
        assert_eq!(got, want);
    }

    fn sprites_none() -> Sprites<'static> {
        Sprites {
            shroud: None,
            fog: None,
            fog_of_war: false,
        }
    }

    /// spec: S-0110 Import mapping (a missing sprite or frame draws no cover)
    #[test]
    fn missing_sprite_or_frame_draws_nothing() {
        let q = ShroudQuirks::default();
        let cover = Cover {
            cell: (0, 0),
            level: 0,
            shroud: 15,
            fog: None,
        };
        let none = Sprites {
            shroud: None,
            fog: None,
            fog_of_war: false,
        };
        let a = light_alpha((-30, 0), (60, 30), &[cover], none, &[], &q);
        assert!(a.iter().all(|&v| v == 127));
        let mut short = uniform_sprite(0, 60, 30, 0, 0);
        short.frames.truncate(15);
        let a = light_alpha((-30, 0), (60, 30), &[cover], sprites(&short), &[], &q);
        assert!(a.iter().all(|&v| v == 127));
    }

    /// The per-pixel order of S-0110 (*State and ordering*, claims 5 and
    /// 7) written plainly, for checking that [`light_alpha`] with its
    /// clipping and skipped frames gives the same values.
    fn plain_light_alpha(
        origin: (i32, i32),
        size: (u32, u32),
        covers: &[Cover],
        sprites: Sprites<'_>,
        q: &ShroudQuirks,
    ) -> Vec<u8> {
        let (w, h) = (size.0 as i32, size.1 as i32);
        let mut a = vec![DEFAULT_LIGHT_ALPHA as u8; (w * h) as usize];
        let shroud_sprite = if sprites.fog_of_war {
            sprites.fog
        } else {
            sprites.shroud
        };
        for c in covers {
            let (cl, ct) = canvas_origin(c.cell, c.level, q);
            let mut apply = |sprite: Option<&CoverSprite>, piece: u8, f: fn(u8, u8) -> u8| {
                let Some(frame) = sprite.and_then(|s| s.frame(piece)) else {
                    return;
                };
                let (fw, fh) = (frame.image.width() as i32, frame.image.height() as i32);
                for fy in 0..fh {
                    for fx in 0..fw {
                        let (cx, cy) = (frame.x + fx, frame.y + fy);
                        if !(0..CANVAS_WIDTH).contains(&cx) || !(0..CANVAS_HEIGHT).contains(&cy) {
                            continue;
                        }
                        let (vx, vy) = (cl + cx - origin.0, ct + cy - origin.1);
                        if (0..w).contains(&vx) && (0..h).contains(&vy) {
                            let i = (vy * w + vx) as usize;
                            a[i] = f(a[i], frame.image.pixels()[(fy * fw + fx) as usize]);
                        }
                    }
                }
            };
            apply(shroud_sprite, c.shroud, shroud_pixel);
            if let Some(fog) = c.fog {
                apply(sprites.fog, fog, fog_pixel);
            }
        }
        a
    }

    /// spec: S-0110 State and ordering, claims 5 and 7 (the clipped rows and the skipped frames
    /// that change nothing give the plain per-pixel result)
    #[test]
    fn clipped_rows_match_the_plain_order() {
        // A small fixed generator for the test's sprites and covers.
        let mut seed = 0x2545_f491_u32;
        let mut next = move |n: u32| {
            seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
            (seed >> 16) % n
        };
        let values = [0u8, 40, 126, 127, 128, 200, 254, 255];
        let sprite = |next: &mut dyn FnMut(u32) -> u32| CoverSprite {
            frames: (0..PIECES)
                .map(|i| {
                    if i % 11 == 10 {
                        return None;
                    }
                    let (w, h) = (1 + next(70), 1 + next(40));
                    // Some frames are all 254, or all 127 and above, and change nothing.
                    let pixels = match i % 3 {
                        0 => vec![SHROUD_TRANSPARENT; (w * h) as usize],
                        1 => (0..w * h).map(|_| values[next(8) as usize]).collect(),
                        _ => (0..w * h).map(|_| 127 + next(129) as u8).collect(),
                    };
                    Some(CoverFrame::new(
                        IndexedImage::new(w, h, pixels).unwrap(),
                        next(30) as i32 - 10,
                        next(20) as i32 - 6,
                    ))
                })
                .collect(),
        };
        let (shroud, fog) = (sprite(&mut next), sprite(&mut next));
        let mut changed = 0;
        for round in 0..24 {
            let q = ShroudQuirks {
                shroud_on_flat_grid: round % 4 != 3,
            };
            let mut covers = Vec::new();
            for x in 0..8 {
                for y in 0..8 {
                    if next(4) == 0 {
                        continue;
                    }
                    covers.push(Cover {
                        cell: (x, y),
                        level: next(5) as i32,
                        shroud: next(PIECES as u32 + 2) as u8,
                        fog: (next(2) == 0).then(|| next(PIECES as u32) as u8),
                    });
                }
            }
            covers.sort_by_key(|c| (c.cell.0 + c.cell.1, c.cell.0));
            let origin = (next(400) as i32 - 300, next(300) as i32 - 60);
            let size = (1 + next(300), 1 + next(200));
            let sprites = Sprites {
                shroud: Some(&shroud),
                fog: Some(&fog),
                fog_of_war: round % 2 == 1,
            };
            let plain = plain_light_alpha(origin, size, &covers, sprites, &q);
            changed += usize::from(plain.iter().any(|&v| v != DEFAULT_LIGHT_ALPHA as u8));
            assert_eq!(
                light_alpha(origin, size, &covers, sprites, &[], &q),
                plain,
                "round {round}"
            );
            // Sub-rectangle updates match the full buffer pixel-for-pixel.
            let mut tiled = vec![0u8; (size.0 * size.1) as usize];
            let mx = size.0 / 2;
            let my = size.1 / 2;
            for r in [
                [0, 0, mx, my],
                [mx, 0, size.0 - mx, my],
                [0, my, mx, size.1 - my],
                [mx, my, size.0 - mx, size.1 - my],
            ] {
                light_alpha_rect_into(&mut tiled, origin, size, r, &covers, sprites, &[], &q);
            }
            assert_eq!(tiled, plain, "round {round} sub-rects");
        }
        // Most rounds change some values, so the comparison means something.
        assert!(changed >= 12, "{changed} rounds changed values");
    }

    /// spec: S-0110 claim 2, T1: the 256-entry LUT matches the direct
    /// corner-reduction + T1 search for every neighbour bitmask.
    #[test]
    fn piece_lut_matches_t1_for_all_256_masks() {
        for m in 0..=255u8 {
            let b = |i: u8| m & (1 << i) != 0;
            let c = Covered {
                n: b(0),
                e: b(1),
                s: b(2),
                w: b(3),
                nw: b(4),
                ne: b(5),
                se: b(6),
                sw: b(7),
            };
            let corner = |on: bool, x: bool, y: bool| on && !x && !y;
            let mut set = 0u8;
            for (on, bit) in [
                (c.n, N),
                (c.e, E),
                (c.s, S),
                (c.w, W),
                (corner(c.nw, c.n, c.w), NW),
                (corner(c.ne, c.n, c.e), NE),
                (corner(c.se, c.s, c.e), SE),
                (corner(c.sw, c.s, c.w), SW),
            ] {
                if on {
                    set |= bit;
                }
            }
            let expected = if set & 0xF0 == 0 {
                set
            } else {
                T1.iter().find(|(s, _)| *s == set).unwrap().1
            };
            assert_eq!(piece(c), expected, "mask {m:#010b}");
        }
    }

    /// spec: S-0110 claim 5. An index of 127 preserves the initial light
    /// but writes it over a previous cover. It cannot be skipped in general.
    #[test]
    fn neutral_shroud_writes_are_distinct_from_transparency() {
        let mut f = CoverFrame::new(IndexedImage::new(2, 1, vec![127, 254]).unwrap(), 0, 0);
        assert!(f.preserves_default_shroud());
        assert!(!f.is_shroud_noop());
        assert_eq!(shroud_pixel(50, f.image().pixels()[0]), 127);
        f.set_image(IndexedImage::new(2, 1, vec![126, 254]).unwrap());
        assert!(!f.preserves_default_shroud());
        assert!(!f.is_fog_noop());
        f.set_image(IndexedImage::new(2, 1, vec![254; 2]).unwrap());
        assert!(f.preserves_default_shroud() && f.is_shroud_noop() && f.is_fog_noop());
    }

    /// spec: S-0110 claim 5. Only the part intersecting the view resets.
    #[test]
    fn oversized_light_rect_clips_without_wrapping_its_far_edge() {
        let mut a = [0; 6];
        let q = ShroudQuirks::default();
        light_alpha_rect_into(
            &mut a,
            (0, 0),
            (3, 2),
            [1, 0, u32::MAX, u32::MAX],
            &[],
            sprites_none(),
            &[],
            &q,
        );
        assert_eq!(a, [0, 127, 127, 0, 127, 127]);
        light_alpha_rect_into(
            &mut a,
            (0, 0),
            (3, 2),
            [u32::MAX, 0, 2, 2],
            &[],
            sprites_none(),
            &[],
            &q,
        );
        assert_eq!(a, [0, 127, 127, 0, 127, 127]);
    }

    /// spec: S-0110 claims 3 and 5. The same index may later have a
    /// different rectangle or different pixels.
    #[test]
    fn cover_snapshots_share_pixels_and_detect_edits() {
        let image = IndexedImage::new(4, 4, vec![1; 16]).unwrap();
        let mut sprite = CoverSprite {
            frames: vec![Some(CoverFrame::new(image.clone(), 3, 5)), None],
        };
        let held = sprite.clone();
        assert!(Arc::ptr_eq(
            &held.frame(0).unwrap().image,
            &sprite.frame(0).unwrap().image
        ));
        let frame = sprite.frames[0].as_mut().unwrap();
        frame.set_image(IndexedImage::new(4, 4, vec![2; 16]).unwrap());
        assert_ne!(sprite, held);
        sprite.frames[0].as_mut().unwrap().set_image(image);
        assert_eq!(sprite, held);
        sprite.frames[0].as_mut().unwrap().x += 1;
        assert_ne!(sprite, held);
        sprite.frames[0].as_mut().unwrap().x -= 1;
        sprite.frames[0].as_mut().unwrap().y -= 1;
        assert_ne!(sprite, held);
        sprite.frames[0].as_mut().unwrap().y += 1;
        sprite.frames.swap(0, 1);
        assert_ne!(sprite, held);
    }
}
