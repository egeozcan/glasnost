//! Shroud covers of the live game (S-0110): the cover sprites read at load
//! and the light-alpha values of a view, from the simulation's explored
//! states for the house the user controls (S-0409).

use glasnost_fmt::shp::Shp;
use glasnost_map::CellXY;
use glasnost_render::projection::TERRAIN_LIFT;
use glasnost_render::scene::View;
use glasnost_render::shroud::{
    self, CANVAS_HEIGHT, CANVAS_WIDTH, Cover, CoverSprite, Covered, Glow, ShroudQuirks, Sprites,
};
use glasnost_sim::econ::shroud::explored;
use glasnost_sim::world::{HouseId, World};

use super::build::Assets;

/// The shroud sprite's file (S-0110 Import mapping, resolved by S-0005).
pub const SHROUD_FILE: &[u8] = b"SHROUD.SHP"; // spec: S-0110 Import mapping (file SHROUD.SHP)

/// The fog sprite's file (S-0110 Import mapping, resolved by S-0005).
pub const FOG_FILE: &[u8] = b"FOG.SHP"; // spec: S-0110 Import mapping (file FOG.SHP)

/// The two cover sprites (S-0110 claim 3), when the data has them.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CoverSprites {
    /// The shroud sprite.
    pub shroud: Option<CoverSprite>,
    /// The fog sprite.
    pub fog: Option<CoverSprite>,
}

impl CoverSprites {
    /// Keep the current immutable images and report whether the old ones
    /// gave the same light. A reload can replace just one frame, including
    /// its offset, or all the images with byte-identical copies.
    pub(crate) fn refresh(&mut self, current: &Self) -> bool {
        fn sprite(kept: &mut Option<CoverSprite>, current: &Option<CoverSprite>) -> bool {
            match (kept.as_mut(), current) {
                (None, None) => true,
                (Some(a), Some(b)) if a.frames.len() == b.frames.len() => {
                    let mut same = true;
                    for (old, new) in a.frames.iter_mut().zip(&b.frames) {
                        let shared = match (old.as_ref(), new) {
                            (None, None) => true,
                            (Some(before), Some(after)) => {
                                std::ptr::eq(before.image(), after.image())
                                    && (before.x, before.y) == (after.x, after.y)
                            }
                            _ => false,
                        };
                        if !shared {
                            same = same && old == new;
                            old.clone_from(new);
                        }
                    }
                    same
                }
                _ => {
                    kept.clone_from(current);
                    false
                }
            }
        }
        let shroud = sprite(&mut self.shroud, &current.shroud);
        let fog = sprite(&mut self.fog, &current.fog);
        shroud && fog
    }

    /// design: watch mode. A partial art pack may lack either full-cover
    /// frame. Use a hard-edged diamond for that frame in watch games.
    pub(crate) fn for_watch(&mut self) {
        use glasnost_fmt::image::IndexedImage;
        let (w, h) = (CANVAS_WIDTH, CANVAS_HEIGHT);
        let half = |y: i32| (2 * (y + 1).min(h - y) - 1).max(0);
        // spec: S-0110 claims 1, 4 and F1 (the full piece and neutral indices)
        for (sprite, inside, outside) in [
            (&mut self.shroud, 0, shroud::SHROUD_TRANSPARENT),
            (&mut self.fog, 76, shroud::FOG_NEUTRAL as u8),
        ] {
            let sprite = sprite.get_or_insert_default();
            if sprite.frame(shroud::FULL_COVER).is_some() {
                continue;
            }
            let mut pixels = vec![outside; (w * h) as usize];
            for y in 0..h {
                let half = half(y);
                let middle = y * w + w / 2;
                pixels[(middle - half) as usize..(middle + half) as usize].fill(inside);
            }
            let i = usize::from(shroud::FULL_COVER);
            if sprite.frames.len() <= i {
                sprite.frames.resize(i + 1, None);
            }
            sprite.frames[i] = Some(shroud::CoverFrame::new(
                IndexedImage::new(w as u32, h as u32, pixels).expect("one cell"),
                0,
                0,
            ));
        }
        // Fog subtracts light. A sprite with a bleeding edge would dim
        // the overlap twice, leaving dark seams across scouted terrain.
        // Give every pixel to just one diamond, keeping the soft edge
        // inside each of the original transition pieces.
        if let Some(fog) = &mut self.fog {
            for f in fog.frames.iter_mut().flatten() {
                let (width, height) = (f.image().width(), f.image().height());
                let mut pixels = f.image().pixels().to_vec();
                for (i, pixel) in pixels.iter_mut().enumerate() {
                    let x = f.x + (i % width as usize) as i32 - w / 2;
                    let r = half(f.y + (i / width as usize) as i32);
                    if !(-r..r).contains(&x) {
                        *pixel = shroud::FOG_NEUTRAL as u8;
                    }
                }
                f.set_image(
                    IndexedImage::new(width, height, pixels).expect("unchanged dimensions"),
                );
            }
        }
    }

    /// spec: S-0110 claims 3 and 5. With no glows, absent or inert
    /// pieces leave the starting light alpha everywhere. Watch mode
    /// uses the shroud sprite for shroud, then the fog sprite for fog.
    pub(crate) fn is_default_alpha(&self, covers: &[Cover]) -> bool {
        covers.iter().all(|c| {
            self.shroud
                .as_ref()
                .and_then(|s| s.frame(c.shroud))
                .is_none_or(shroud::CoverFrame::preserves_default_shroud)
                && c.fog
                    .and_then(|i| self.fog.as_ref()?.frame(i))
                    .is_none_or(shroud::CoverFrame::is_fog_noop)
        })
    }

    /// Reads both sprites from `assets`, with a warning for each that is
    /// missing or does not decode.
    pub fn load(assets: &Assets) -> (Self, Vec<String>) {
        let mut warnings = Vec::new();
        let mut read = |file: &[u8], what: &str| {
            let sprite = assets
                .get(file)
                .and_then(|b| Shp::parse(b).ok())
                .map(|s| CoverSprite::from_shp(&s));
            if sprite.is_none() {
                // spec: S-0110 Import mapping (a missing sprite draws no cover; the importer warns)
                warnings.push(format!(
                    "{} is missing or unreadable: {what} (S-0110)",
                    String::from_utf8_lossy(file)
                ));
            }
            sprite
        };
        let shroud = read(SHROUD_FILE, "no shroud pieces are drawn");
        let fog = read(FOG_FILE, "no pieces would be drawn with fog of war on");
        (Self { shroud, fog }, warnings)
    }
}

/// The covers of the legal cells whose canvas meets `view`, in the
/// observable order (S-0110 State and ordering: increasing *x* + *y*).
///
/// Only the cells whose canvas can reach the view are asked: a canvas's
/// column depends on *x* − *y* alone and its row on *x* + *y* and the cell's
/// level (S-0110 F2, S-0101 F1), so the candidates are a band of each,
/// widened by every level a cell can have; each candidate still takes the
/// full test. Explored states are read once per cell.
pub fn covers(world: &World, house: HouseId, view: &View, q: &ShroudQuirks) -> Vec<Cover> {
    covers_inner(world, house, None, view, q)
}

/// The normal explored map with an optional, presentation-only live
/// sight overlay. It cannot change any house's simulation sight.
pub(crate) fn watch_covers(world: &World, sight: &super::watch::Sight, view: &View) -> Vec<Cover> {
    let fog_sight = sight.fog().then_some(sight);
    covers_inner(
        world,
        sight.house,
        fog_sight,
        view,
        &ShroudQuirks::default(),
    )
}

/// Single-pass memoized cover builder shared by [`covers`] and
/// [`watch_covers`]: each cell's explored and live-sight answers are queried
/// at most once across all 9 neighbour lookups, and covered cells take
/// [`shroud::FULL_COVER`] directly without querying neighbours.
fn covers_inner(
    world: &World,
    house: HouseId,
    fog_sight: Option<&super::watch::Sight>,
    view: &View,
    q: &ShroudQuirks,
) -> Vec<Cover> {
    let grid = &world.cells.grid;
    let (ox, oy) = view.origin;
    let (vw, vh) = (view.size.0 as i32, view.size.1 as i32);
    // How far a level can move a canvas up or down (S-0110 Edge cases: only with
    // quirks.shroud_on_flat_grid off; S-0101 claim 4).
    let (lift_lo, lift_hi) = if q.shroud_on_flat_grid {
        (0, 0)
    } else {
        (
            TERRAIN_LIFT * i32::from(i8::MIN),
            TERRAIN_LIFT * i32::from(i8::MAX),
        )
    };
    // S-0110 F2 with S-0101 F1: the canvas of (x, y) spans columns 30(x − y) − 30 to
    // 30(x − y) + 29 and rows 15(x + y) − lift to 15(x + y) − lift + 29; a band one cell
    // wider on each side than the inequalities need.
    let (cw, ch) = (CANVAS_WIDTH / 2, CANVAS_HEIGHT / 2);
    let u_lo = (ox - CANVAS_WIDTH).div_euclid(cw) - 1;
    let u_hi = (ox + vw + CANVAS_WIDTH).div_euclid(cw) + 1;
    let v_lo = (oy - CANVAS_HEIGHT + lift_lo).div_euclid(ch) - 1;
    let v_hi = (oy + vh + lift_hi).div_euclid(ch) + 1;
    let (x_lo, y_lo) = (
        (u_lo + v_lo).div_euclid(2) - 1,
        (v_lo - u_hi).div_euclid(2) - 1,
    );
    let (x_hi, y_hi) = (
        (u_hi + v_hi).div_euclid(2) + 2,
        (v_hi - u_lo).div_euclid(2) + 2,
    );
    let bw = (x_hi - x_lo + 1).max(0) as usize;
    let bh = (y_hi - y_lo + 1).max(0) as usize;
    // Per-cell memo byte:
    //   bit 0: explored queried, bit 1: covered (!explored)
    //   bit 2: fog queried,      bit 3: dim (!clear)
    const EXP_ASKED: u8 = 1 << 0;
    const EXP_COVERED: u8 = 1 << 1;
    const FOG_ASKED: u8 = 1 << 2;
    const FOG_DIM: u8 = 1 << 3;
    let memo: Vec<std::cell::Cell<u8>> = vec![std::cell::Cell::new(0); bw * bh];
    let cell_slot = |x: i32, y: i32| {
        (x >= x_lo && y >= y_lo && x <= x_hi && y <= y_hi)
            .then(|| &memo[(y - y_lo) as usize * bw + (x - x_lo) as usize])
    };
    let covered = |x: i32, y: i32| -> bool {
        let slot = cell_slot(x, y);
        if let Some(m) = slot {
            let bits = m.get();
            if bits & EXP_ASKED != 0 {
                return bits & EXP_COVERED != 0;
            }
            let v = !explored(world, house, CellXY::new(x, y));
            m.set(bits | EXP_ASKED | if v { EXP_COVERED } else { 0 });
            v
        } else {
            !explored(world, house, CellXY::new(x, y))
        }
    };
    let dim = |sight: &super::watch::Sight, x: i32, y: i32| -> bool {
        let slot = cell_slot(x, y);
        if let Some(m) = slot {
            let bits = m.get();
            if bits & FOG_ASKED != 0 {
                return bits & FOG_DIM != 0;
            }
            let v = if bits & EXP_ASKED != 0 {
                (bits & EXP_COVERED != 0) || !sight.active_cell(world, CellXY::new(x, y))
            } else {
                let cov = !explored(world, house, CellXY::new(x, y));
                let fog_v = cov || !sight.active_cell(world, CellXY::new(x, y));
                m.set(
                    bits | EXP_ASKED
                        | if cov { EXP_COVERED } else { 0 }
                        | FOG_ASKED
                        | if fog_v { FOG_DIM } else { 0 },
                );
                return fog_v;
            };
            m.set(bits | FOG_ASKED | if v { FOG_DIM } else { 0 });
            v
        } else {
            !sight.clear(world, CellXY::new(x, y))
        }
    };
    let mut out = Vec::new();
    // spec: S-0110 State and ordering (cells by increasing x + y): v is x + y and, at one v,
    // x = (u + v) / 2 grows with u, so the loops emit the covers by (x + y, x) without a sort
    // (design: render (#119))
    for v in v_lo..=v_hi {
        // u and v have the parity of x + y and x − y: equal.
        let u_first = if (u_lo - v).rem_euclid(2) == 0 {
            u_lo
        } else {
            u_lo + 1
        };
        for u in (u_first..=u_hi).step_by(2) {
            let c = CellXY::new((u + v) / 2, (v - u) / 2);
            let Some(cell) = grid.get(c) else { continue };
            let level = i32::from(cell.level);
            // spec: S-0110 claim 1 (every legal cell whose canvas meets the battlefield view)
            if !shroud::canvas_in_view((c.x, c.y), level, view.origin, view.size, q) {
                continue;
            }
            // spec: S-0110 claims 1 and 2 (unexplored gets piece 15 without reading neighbours;
            // explored gets claim 2's piece for its covered neighbours)
            let shroud_piece = if covered(c.x, c.y) {
                shroud::FULL_COVER
            } else {
                shroud::piece(Covered::of(c.x, c.y, covered))
            };
            // spec: S-0110 claim 4 (fog of war is off in skirmish; watch mode uses live sight)
            let fog = fog_sight.map(|sight| {
                if dim(sight, c.x, c.y) {
                    shroud::FULL_COVER
                } else {
                    shroud::piece(Covered::of(c.x, c.y, |nx, ny| dim(sight, nx, ny)))
                }
            });
            out.push(Cover {
                cell: (c.x, c.y),
                level,
                shroud: shroud_piece,
                fog,
            });
        }
    }
    out
}

/// The light-alpha values of `view` (row by row) after the covers of the
/// house's explored states (S-0110 claims 1 to 10), with no light-glow
/// image (claim 6).
pub fn light_alpha(
    world: &World,
    house: HouseId,
    view: &View,
    sprites: &CoverSprites,
    q: &ShroudQuirks,
) -> Vec<u8> {
    let covers = covers(world, house, view, q);
    alpha_of(
        Light {
            covers: &covers,
            glows: &[],
        },
        view,
        sprites,
        q,
    )
}

/// What acts on the light-alpha values of a drawn frame (S-0110 claims 5
/// and 6): the shroud covers of the view (the [`covers`] of it) and the
/// light-glow images placed in world pixels, which act after every cover
/// in the order given (S-0110 claim 11: the order their objects entered
/// play, [`super::glow`]).
#[derive(Clone, Copy, Debug)]
pub struct Light<'a> {
    /// The covers, ordered as [`covers`] gives them.
    pub covers: &'a [Cover],
    /// The glows.
    pub glows: &'a [Glow<'a>],
}

/// The light-alpha values of `view` (row by row) after `light`'s covers
/// and then its glows ([`light_alpha`] with them given).
pub fn alpha_of(
    light: Light<'_>,
    view: &View,
    sprites: &CoverSprites,
    q: &ShroudQuirks,
) -> Vec<u8> {
    // spec: S-0110 claim 6 (the glows act on the values that the pieces of all cells produced in the same drawn frame)
    shroud::light_alpha(
        view.origin,
        view.size,
        light.covers,
        sprites_of(sprites),
        light.glows,
        q,
    )
}

/// The cover sprites as the light-alpha pass takes them.
fn sprites_of(sprites: &CoverSprites) -> Sprites<'_> {
    Sprites {
        shroud: sprites.shroud.as_ref(),
        fog: sprites.fog.as_ref(),
        // spec: S-0110 Import mapping (fog of war always off in skirmish)
        fog_of_war: false,
    }
}

/// Updates `kept` (the light-alpha values of a stationary `view`, matching
/// `kept_light`) in place for `light` by diffing covers and glows, finding
/// bounded dirty sub-rectangles, and recomputing only those sub-rectangles in
/// S-0110's exact observable order. Returns the view-relative dirty
/// rectangles `[x, y, width, height]` that were updated (empty when no pixel
/// could have changed).
pub fn alpha_updated(
    kept: &mut [u8],
    kept_light: Light<'_>,
    light: Light<'_>,
    view: &View,
    sprites: &CoverSprites,
    q: &ShroudQuirks,
) -> Vec<[u32; 4]> {
    let (vw, vh) = (i64::from(view.size.0), i64::from(view.size.1));
    let expected = (view.size.0 as usize).checked_mul(view.size.1 as usize);
    if vw == 0 || vh == 0 || Some(kept.len()) != expected {
        return Vec::new();
    }
    let full = [0, 0, view.size.0, view.size.1];
    let mut dirty: Vec<[u32; 4]> = Vec::new();
    // A glow can be completely outside the view. Clip its edges in
    // widened coordinates before converting to view-relative indices.
    let clip_push = |dirty: &mut Vec<_>, l: i32, t: i32, w: u32, h: u32| {
        let x = i64::from(l) - i64::from(view.origin.0);
        let y = i64::from(t) - i64::from(view.origin.1);
        let (x0, y0) = (x.max(0), y.max(0));
        let (x1, y1) = ((x + i64::from(w)).min(vw), (y + i64::from(h)).min(vh));
        if x0 < x1 && y0 < y1 {
            dirty.push([x0 as u32, y0 as u32, (x1 - x0) as u32, (y1 - y0) as u32]);
        }
    };
    let push_cover = |dirty: &mut Vec<_>, c: &Cover| {
        let (cl, ct) = shroud::canvas_origin(c.cell, c.level, q);
        clip_push(dirty, cl, ct, CANVAS_WIDTH as u32, CANVAS_HEIGHT as u32);
    };
    let cover_key = |c: &Cover| (c.cell.0 + c.cell.1, c.cell.0);
    let covers_sorted = kept_light
        .covers
        .windows(2)
        .all(|w| cover_key(&w[0]) <= cover_key(&w[1]))
        && light
            .covers
            .windows(2)
            .all(|w| cover_key(&w[0]) <= cover_key(&w[1]));
    if !covers_sorted {
        dirty.push(full);
    } else {
        let (old_c, new_c) = (kept_light.covers, light.covers);
        let (mut i, mut j) = (0usize, 0usize);
        while i < old_c.len() && j < new_c.len() {
            let ko = cover_key(&old_c[i]);
            let kn = cover_key(&new_c[j]);
            match ko.cmp(&kn) {
                std::cmp::Ordering::Less => {
                    push_cover(&mut dirty, &old_c[i]);
                    i += 1;
                }
                std::cmp::Ordering::Greater => {
                    push_cover(&mut dirty, &new_c[j]);
                    j += 1;
                }
                std::cmp::Ordering::Equal => {
                    let a = &old_c[i];
                    let b = &new_c[j];
                    let co = shroud::canvas_origin(a.cell, a.level, q);
                    let cn = shroud::canvas_origin(b.cell, b.level, q);
                    if co != cn || a.shroud != b.shroud || a.fog != b.fog {
                        push_cover(&mut dirty, a);
                        if cn != co {
                            push_cover(&mut dirty, b);
                        }
                    }
                    i += 1;
                    j += 1;
                }
            }
        }
        while i < old_c.len() {
            push_cover(&mut dirty, &old_c[i]);
            i += 1;
        }
        while j < new_c.len() {
            push_cover(&mut dirty, &new_c[j]);
            j += 1;
        }
    }
    // Diff glows via longest common prefix and suffix: any pixel outside the
    // differing middle glows receives the exact same glow sequence in order.
    let same_glow = |a: &Glow<'_>, b: &Glow<'_>| {
        (a.x, a.y) == (b.x, b.y) && (std::ptr::eq(a.image, b.image) || a.image == b.image)
    };
    let (old_g, new_g) = (kept_light.glows, light.glows);
    let prefix = old_g
        .iter()
        .zip(new_g.iter())
        .take_while(|(a, b)| same_glow(a, b))
        .count();
    let max_suffix = (old_g.len() - prefix).min(new_g.len() - prefix);
    let suffix = old_g[old_g.len() - max_suffix..]
        .iter()
        .rev()
        .zip(new_g[new_g.len() - max_suffix..].iter().rev())
        .take_while(|(a, b)| same_glow(a, b))
        .count();
    for g in old_g[prefix..old_g.len() - suffix]
        .iter()
        .chain(&new_g[prefix..new_g.len() - suffix])
    {
        clip_push(&mut dirty, g.x, g.y, g.image.width(), g.image.height());
    }
    if dirty.is_empty() {
        return dirty;
    }
    let dirty = coalesce_dirty_rects(dirty, view.size);
    let sp = sprites_of(sprites);
    for &rect in &dirty {
        shroud::light_alpha_rect_into(
            kept,
            view.origin,
            view.size,
            rect,
            light.covers,
            sp,
            light.glows,
            q,
        );
    }
    dirty
}

/// Merges overlapping and nearby dirty sub-rectangles into a small list of
/// disjoint (or bounded-waste) rectangles, falling back to the full view
/// when most of the view is dirty.
fn coalesce_dirty_rects(rects: Vec<[u32; 4]>, size: (u32, u32)) -> Vec<[u32; 4]> {
    const WASTE_CAP: u64 = 4096;
    const MAX_RECTS: usize = 8;
    const MAX_STEPS: usize = 2048;
    let full = [0, 0, size.0, size.1];
    let mut steps_left = MAX_STEPS;
    let mut merged: Vec<([u32; 4], u64)> = Vec::with_capacity(MAX_RECTS);
    for r in rects {
        if r[2] == 0 || r[3] == 0 {
            continue;
        }
        let mut cur = (r, 0u64);
        loop {
            // Reserve enough work for a whole scan before attempting one.
            if merged.len() > steps_left {
                return vec![full];
            }
            let mut hit = None;
            for (idx, &(other, waste)) in merged.iter().enumerate() {
                steps_left -= 1;
                let Some((bounds, added)) =
                    glasnost_render::scene::bounding_rect_with_waste(cur.0, other)
                else {
                    continue;
                };
                // Overlap is not a saving. Count each gap from earlier
                // merges even if one of today's boxes could cover it.
                let total = cur.1.saturating_add(waste).saturating_add(added);
                if total <= WASTE_CAP {
                    hit = Some((idx, bounds, total));
                    break;
                }
            }
            let Some((idx, bounds, waste)) = hit else {
                if merged.len() == MAX_RECTS {
                    return vec![full];
                }
                merged.push(cur);
                break;
            };
            merged.swap_remove(idx);
            cur = (bounds, waste);
        }
    }
    let area = |r: [u32; 4]| u128::from(r[2]) * u128::from(r[3]);
    let total_px: u128 = merged.iter().map(|&(r, _)| area(r)).sum();
    if total_px * 4 >= area(full) * 3 {
        vec![full]
    } else {
        merged.into_iter().map(|(r, _)| r).collect()
    }
}

/// [`alpha_of`] for `view`, given `kept`, the values of a view of the same
/// size at world pixel `kept_origin` after `kept_light` (both cover lists
/// [`covers`] of their views, with the same sprites): the same values.
///
/// design: render (#118) (a scrolled view moves the kept values and makes
/// only the strips it uncovers): a pixel's value depends only on the covers
/// whose canvas holds it, in their order (S-0110 claims 5, 7 and 10), then
/// on the glows whose rectangle holds it, in their order (claim 6), and
/// every cover whose canvas meets the part both views show is in both lists,
/// in the same order (State and ordering). So when those covers and those
/// glows are the same in both, that part keeps its values; the strips the
/// view uncovers are made from all of `light`, each pixel clipped to its
/// strip as the view clips it. Otherwise (a glow over that part changed,
/// came or went: #476), or with no part shown by both, the view is made
/// afresh in place reusing `kept`'s buffer.
pub fn alpha_moved(
    mut kept: Vec<u8>,
    kept_origin: (i32, i32),
    kept_light: Light<'_>,
    light: Light<'_>,
    view: &View,
    sprites: &CoverSprites,
    q: &ShroudQuirks,
) -> Vec<u8> {
    let (w, h) = (i64::from(view.size.0), i64::from(view.size.1));
    let expected = (view.size.0 as usize).checked_mul(view.size.1 as usize);
    let (ox, oy) = (i64::from(view.origin.0), i64::from(view.origin.1));
    let (kx, ky) = (i64::from(kept_origin.0), i64::from(kept_origin.1));
    // The world pixels both views show: [x0, x1) × [y0, y1).
    let (x0, x1) = (ox.max(kx), (ox + w).min(kx + w));
    let (y0, y1) = (oy.max(ky), (oy + h).min(ky + h));
    let sp = sprites_of(sprites);
    if Some(kept.len()) != expected {
        return alpha_of(light, view, sprites, q);
    }
    if x0 >= x1 || y0 >= y1 {
        shroud::light_alpha_into(
            &mut kept,
            view.origin,
            view.size,
            light.covers,
            sp,
            light.glows,
            q,
        );
        return kept;
    }
    // spec: S-0110 claim 7 (a cover acts only inside its 60 × 30 canvas)
    let meets = |c: &&Cover| {
        let (cl, ct) = shroud::canvas_origin(c.cell, c.level, q);
        let (cl, ct) = (i64::from(cl), i64::from(ct));
        cl < x1
            && cl + i64::from(CANVAS_WIDTH) > x0
            && ct < y1
            && ct + i64::from(CANVAS_HEIGHT) > y0
    };
    // spec: S-0110 claim 6 (a glow acts on every pixel of its image frame's rectangle, and only there)
    let glow_meets = |g: &&Glow<'_>| {
        let (x, y) = (i64::from(g.x), i64::from(g.y));
        x < x1
            && x + i64::from(g.image.width()) > x0
            && y < y1
            && y + i64::from(g.image.height()) > y0
    };
    // design: perf (#550): the same image frame (the same sprite's) is the same image without
    // comparing its pixels; others are compared by value as before
    let same = |a: &Glow<'_>, b: &Glow<'_>| {
        (a.x, a.y) == (b.x, b.y) && (std::ptr::eq(a.image, b.image) || a.image == b.image)
    };
    let mut was = kept_light.glows.iter().filter(glow_meets);
    let mut now = light.glows.iter().filter(glow_meets);
    let glows_kept = loop {
        match (was.next(), now.next()) {
            (None, None) => break true,
            (Some(a), Some(b)) if same(a, b) => {}
            _ => break false,
        }
    };
    if !glows_kept
        || !kept_light
            .covers
            .iter()
            .filter(meets)
            .eq(light.covers.iter().filter(meets))
    {
        shroud::light_alpha_into(
            &mut kept,
            view.origin,
            view.size,
            light.covers,
            sp,
            light.glows,
            q,
        );
        return kept;
    }
    // Each shown row moves from its kept place to its new one; rows are
    // taken before they are written over (moving up, from the top).
    let n = (x1 - x0) as usize;
    let mut move_row = |y: i64| {
        let from = ((y - ky) * w + (x0 - kx)) as usize;
        let to = ((y - oy) * w + (x0 - ox)) as usize;
        kept.copy_within(from..from + n, to);
    };
    if oy > ky {
        (y0..y1).for_each(&mut move_row);
    } else {
        (y0..y1).rev().for_each(&mut move_row);
    }
    // The uncovered strips (view-relative coordinates): the rows above and
    // below the shown part, then its rows' columns to the left and right of it.
    let strips = [
        (0, 0, w, y0 - oy),
        (0, y1 - oy, w, oy + h - y1),
        (0, y0 - oy, x0 - ox, y1 - y0),
        (x1 - ox, y0 - oy, ox + w - x1, y1 - y0),
    ];
    for (sx, sy, sw, sh) in strips {
        if sw <= 0 || sh <= 0 {
            continue;
        }
        shroud::light_alpha_rect_into(
            &mut kept,
            view.origin,
            view.size,
            [sx as u32, sy as u32, sw as u32, sh as u32],
            light.covers,
            sp,
            light.glows,
            q,
        );
    }
    kept
}

/// Inputs to the covers in one view. Their marks and packed sight are
/// compared separately so a hit need not allocate or clone either array.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct ShroudState {
    pub origin: (i32, i32),
    pub size: (u32, u32),
    pub house: Option<HouseId>,
    pub grid_size: (i32, i32),
    pub offmap_shared: bool,
    pub has_shroud: bool,
}

/// Snapshot held by the GPU drawer, including only glows that acted on
/// the view. Their order matters (S-0110 claims 6 and 11).
#[derive(Debug, Default)]
pub(crate) struct ShroudKey {
    pub state: ShroudState,
    pub cover_art: CoverSprites,
    pub glow_art: Option<std::sync::Arc<[super::glow::GlowSprite]>>,
    pub sight_active: Option<std::sync::Arc<[u64]>>,
    pub marks: Vec<u8>,
    pub glows: Vec<super::glow::Placed>,
}

#[cfg(test)]
mod tests {
    use glasnost_fmt::image::IndexedImage;
    use glasnost_render::shroud::{CoverFrame, FULL_COVER, canvas_origin};
    use glasnost_sim::testkit;
    use glasnost_sim::world::Pos;

    use super::*;

    /// A shroud sprite whose piece 15 is black (index 0) and every other
    /// piece transparent (index 254) over the whole canvas.
    fn sprite() -> CoverSprites {
        let frame = |v: u8| {
            Some(CoverFrame::new(
                IndexedImage::new(60, 30, vec![v; 60 * 30]).unwrap(),
                0,
                0,
            ))
        };
        let frames = (0..shroud::PIECES)
            .map(|i| frame(if i == usize::from(FULL_COVER) { 0 } else { 254 }))
            .collect();
        CoverSprites {
            shroud: Some(CoverSprite { frames }),
            fog: None,
        }
    }

    /// A synthetic game in which house 0 has explored one area (S-0409
    /// claim 17) and nothing else.
    fn game() -> World {
        let mut w = testkit::game_with(&testkit::ruleset(), 40, 3);
        let centre = Pos::centre(testkit::mid(40, 0, 0), 0);
        glasnost_sim::econ::shroud::area_reveal(&mut w, HouseId(0), centre, 4);
        w
    }

    /// A view of exactly the canvas of `cell`.
    fn canvas_view(cell: CellXY, q: &ShroudQuirks) -> View {
        View {
            origin: canvas_origin((cell.x, cell.y), 0, q),
            size: (CANVAS_WIDTH as u32, CANVAS_HEIGHT as u32),
            reference: 0,
        }
    }

    /// spec: S-0110 claims 1 and 2 (unexplored: 15; explored: the piece of its unexplored
    /// neighbours); State and ordering (cells by increasing x + y); claim 1 (only cells whose
    /// canvas meets the view)
    #[test]
    fn covers_follow_the_explored_states() {
        let w = game();
        let h = HouseId(0);
        let q = ShroudQuirks::default();
        let cells: Vec<CellXY> = w.cells.grid.iter().map(|(c, _)| c).collect();
        let dark = *cells
            .iter()
            .find(|&&c| !explored(&w, h, c))
            .expect("some cell is not explored");
        let open = *cells
            .iter()
            .find(|&&c| {
                (-1..=1)
                    .all(|dy| (-1..=1).all(|dx| explored(&w, h, CellXY::new(c.x + dx, c.y + dy))))
            })
            .expect("some cell is explored with all its neighbours");
        let c = covers(&w, h, &canvas_view(dark, &q), &q);
        assert!(
            c.windows(2)
                .all(|p| p[0].cell.0 + p[0].cell.1 <= p[1].cell.0 + p[1].cell.1)
        );
        // The canvas and its overlapping neighbours, no more.
        assert!(c.len() <= 9);
        let own = c.iter().find(|k| k.cell == (dark.x, dark.y)).unwrap();
        assert_eq!(own.shroud, FULL_COVER);
        assert_eq!(own.fog, None);
        let c = covers(&w, h, &canvas_view(open, &q), &q);
        let own = c.iter().find(|k| k.cell == (open.x, open.y)).unwrap();
        assert_eq!(own.shroud, 0);
    }

    /// spec: S-0110 claims 5 and 10 (a cell's own pixels set the values of the upper-left quarter
    /// of its canvas, which no lower cell's canvas overlaps); S-0110 Import mapping (no sprite, no
    /// cover)
    #[test]
    fn light_alpha_darkens_unexplored_cells() {
        let w = game();
        let h = HouseId(0);
        let q = ShroudQuirks::default();
        let s = sprite();
        let (mut dark, mut open) = (0, 0);
        for c in w.cells.grid.iter().map(|(c, _)| c).step_by(3) {
            let a = light_alpha(&w, h, &canvas_view(c, &q), &s, &q);
            let want = if !explored(&w, h, c) {
                dark += 1;
                0
            } else if explored(&w, h, CellXY::new(c.x - 1, c.y)) {
                open += 1;
                127
            } else {
                continue;
            };
            assert_eq!(a[(7 * CANVAS_WIDTH + 15) as usize], want, "cell {c:?}");
        }
        assert!(dark > 0 && open > 0);
        let c = w.cells.grid.iter().map(|(c, _)| c).next().unwrap();
        let a = light_alpha(&w, h, &canvas_view(c, &q), &CoverSprites::default(), &q);
        assert!(a.iter().all(|&v| v == 127));
    }

    /// Equivalence test (design: render (#118); passes before and after
    /// the change): with no covers the light-alpha values are 127 at every
    /// pixel of any view, the values a frame starts with, so a caller may
    /// pass none instead.
    /// spec: S-0110 claim 5 (127 before any cover or glow acts)
    #[test]
    fn no_covers_give_the_starting_alpha() {
        let q = ShroudQuirks::default();
        for (origin, size) in [
            ((0, 0), (1, 1)),
            ((-300, 45), (640, 480)),
            ((17, -9), (61, 3)),
        ] {
            let view = View {
                origin,
                size,
                reference: 0,
            };
            let a = alpha_of(lit(&[], &[]), &view, &sprite(), &q);
            assert_eq!(a.len(), (size.0 * size.1) as usize);
            assert!(
                a.iter()
                    .all(|&v| i32::from(v) == glasnost_render::light::DEFAULT_LIGHT_ALPHA)
            );
        }
    }

    /// design: render (#118) (moved values are the values made afresh):
    /// views moved by every kind of step from one whose values are kept, the
    /// shroud unchanged, opened inside the part both views show, or opened
    /// outside it.
    /// spec: S-0110 claims 5, 7 and 10 (a pixel's value after the covers whose canvas holds it)
    #[test]
    fn moved_alpha_is_the_alpha_made_afresh() {
        let w = game();
        let h = HouseId(0);
        let q = ShroudQuirks::default();
        let s = sprite();
        let size = (601, 401);
        let mid = testkit::mid(40, 0, 0);
        let (cx, cy) = canvas_origin((mid.x, mid.y), 0, &q);
        let start = (cx - 300, cy - 200);
        let view = |origin: (i32, i32)| View {
            origin,
            size,
            reference: 0,
        };
        let mut opened_inside = w.clone();
        glasnost_sim::econ::shroud::area_reveal(
            &mut opened_inside,
            h,
            Pos::centre(CellXY::new(mid.x + 6, mid.y + 2), 0),
            1,
        );
        assert!(
            !explored(&w, h, CellXY::new(mid.x + 6, mid.y + 2)),
            "the inside opening is new"
        );
        let mut opened_outside = w.clone();
        glasnost_sim::econ::shroud::area_reveal(
            &mut opened_outside,
            h,
            Pos::centre(CellXY::new(mid.x + 30, mid.y + 30), 0),
            2,
        );
        let mut checked = 0;
        for after in [&w, &opened_inside, &opened_outside] {
            for d in [
                (0, 1),
                (1, 0),
                (-1, 0),
                (0, -1),
                (37, -12),
                (-200, 90),
                (600, 0),
                (601, 0),
                (0, 400),
                (-5, -401),
                (700, 700),
            ] {
                let (from, to) = (view(start), view((start.0 + d.0, start.1 + d.1)));
                let kept_covers = covers(&w, h, &from, &q);
                let kept = alpha_of(lit(&kept_covers, &[]), &from, &s, &q);
                let now = covers(after, h, &to, &q);
                let fresh = alpha_of(lit(&now, &[]), &to, &s, &q);
                let moved = alpha_moved(
                    kept,
                    from.origin,
                    lit(&kept_covers, &[]),
                    lit(&now, &[]),
                    &to,
                    &s,
                    &q,
                );
                assert!(moved == fresh, "a move by {d:?}");
                checked += usize::from(fresh.contains(&0) && fresh.contains(&127));
            }
        }
        assert!(checked > 20, "{checked} moves show both cover and light");
    }

    fn lit<'a>(covers: &'a [Cover], glows: &'a [Glow<'a>]) -> Light<'a> {
        Light { covers, glows }
    }

    // design: watch mode. Each pixel of uniform fog is darkened once,
    // both with missing art and with a fog frame bleeding into neighbours.
    // spec: S-0110 claims 4, 5 and 7 (full piece and light alpha)
    #[test]
    fn watch_fog_has_no_seams_or_holes() {
        let w = game();
        let q = ShroudQuirks::default();
        let view = canvas_view(testkit::mid(40, 0, 0), &q);
        let sight = crate::mapview::watch::Sight::new(&w, HouseId(0), true);
        let covers = watch_covers(&w, &sight, &view);
        let mut sprites = CoverSprites::default();
        for art in [false, true] {
            if art {
                let f = sprites.fog.as_mut().unwrap().frames[usize::from(FULL_COVER)]
                    .as_mut()
                    .unwrap();
                f.set_image(IndexedImage::new(60, 30, vec![76; 60 * 30]).unwrap());
            }
            sprites.for_watch();
            let a = alpha_of(lit(&covers, &[]), &view, &sprites, &q);
            assert!(
                a.iter().all(|&v| v == 76),
                "art present {art}, range {:?}..{:?}",
                a.iter().min(),
                a.iter().max()
            );
        }
    }

    /// A glow image of `w` × `h` whose pixels run 0, 127, 254, 255, 64 in
    /// turn.
    fn glow_image(w: u32, h: u32) -> IndexedImage {
        let values = [0, 127, 254, 255, 64];
        IndexedImage::new(w, h, (0..w * h).map(|i| values[i as usize % 5]).collect()).unwrap()
    }

    /// The view of the moved test, around the explored area.
    fn around(q: &ShroudQuirks) -> ((i32, i32), View) {
        let mid = testkit::mid(40, 0, 0);
        let (cx, cy) = canvas_origin((mid.x, mid.y), 0, q);
        let start = (cx - 300, cy - 200);
        (
            (cx, cy),
            View {
                origin: start,
                size: (601, 401),
                reference: 0,
            },
        )
    }

    /// #476: a light-glow image acts on the values after every cover, on
    /// every pixel of its rectangle in the view and no other, with no index
    /// skipped: an explored pixel under a glow value of 254 is brightened,
    /// a pixel under full shroud stays black.
    /// spec: S-0110 claim 6 (a′ = min(255, ⌊a·g / 127⌋) on the values the pieces of all cells
    /// produced; every pixel of the rectangle in the view takes part; a shroud value of 0 stays 0)
    #[test]
    fn a_glow_acts_after_every_cover() {
        let w = game();
        let h = HouseId(0);
        let q = ShroudQuirks::default();
        let s = sprite();
        let ((cx, cy), view) = around(&q);
        let c = covers(&w, h, &view, &q);
        let image = glow_image(400, 160);
        // Across the explored area and the shroud beyond it on both sides.
        let glow = Glow {
            image: &image,
            x: cx - 170,
            y: cy - 60,
        };
        let plain = alpha_of(lit(&c, &[]), &view, &s, &q);
        let glowed = alpha_of(lit(&c, &[glow]), &view, &s, &q);
        let (vw, vh) = (view.size.0 as i32, view.size.1 as i32);
        let (mut lit_up, mut black) = (0, 0);
        for vy in 0..vh {
            for vx in 0..vw {
                let i = (vy * vw + vx) as usize;
                let (gx, gy) = (view.origin.0 + vx - glow.x, view.origin.1 + vy - glow.y);
                let want = match image
                    .get(gx as u32, gy as u32)
                    .filter(|_| gx >= 0 && gy >= 0)
                {
                    Some(g) => {
                        lit_up += usize::from(g == 254 && plain[i] == 127);
                        black += usize::from(g == 254 && plain[i] == 0);
                        shroud::glow_pixel(plain[i], g)
                    }
                    None => plain[i],
                };
                assert_eq!(glowed[i], want, "view pixel ({vx}, {vy})");
            }
        }
        assert!(lit_up > 0 && black > 0, "{lit_up} lit, {black} black");
        assert!(glowed.contains(&254) && glowed.contains(&0));
    }

    /// #476 with design: render (#118): moved values are the values made
    /// afresh with glows too, also when a glow over the part both views
    /// show moved, came, went or changed its image between the two frames
    /// (no old glow value is kept).
    /// spec: S-0110 claim 6 (the glows of the same drawn frame act)
    #[test]
    fn moved_alpha_with_glows_is_the_alpha_made_afresh() {
        let w = game();
        let h = HouseId(0);
        let q = ShroudQuirks::default();
        let s = sprite();
        let ((cx, cy), from) = around(&q);
        let (a, b) = (glow_image(200, 90), glow_image(201, 90));
        let at = |image, dx: i32| Glow {
            image,
            x: cx - 100 + dx,
            y: cy - 40,
        };
        let kept_covers = covers(&w, h, &from, &q);
        let cases: [(Vec<Glow>, Vec<Glow>); 6] = [
            (vec![at(&a, 0)], vec![at(&a, 0)]),
            (vec![at(&a, 0)], vec![at(&a, 7)]),
            (vec![at(&a, 0)], vec![]),
            (vec![], vec![at(&a, 0)]),
            (vec![at(&a, 0)], vec![at(&b, 0)]),
            (vec![at(&a, 0), at(&b, 300)], vec![at(&b, 300), at(&a, 0)]),
        ];
        let mut changed = 0;
        for (before, after) in &cases {
            let kept_light = lit(&kept_covers, before);
            for d in [(0, 1), (-1, 0), (37, -12), (-200, 90), (600, 0), (700, 700)] {
                let to = View {
                    origin: (from.origin.0 + d.0, from.origin.1 + d.1),
                    ..from
                };
                let kept = alpha_of(kept_light, &from, &s, &q);
                let now = covers(&w, h, &to, &q);
                let fresh = alpha_of(lit(&now, after), &to, &s, &q);
                let moved =
                    alpha_moved(kept, from.origin, kept_light, lit(&now, after), &to, &s, &q);
                assert!(
                    moved == fresh,
                    "glows {before:?} to {after:?}, a move by {d:?}"
                );
                changed += usize::from(fresh != alpha_of(lit(&now, &[]), &to, &s, &q));
            }
        }
        // Five cases end with a glow, and four of the six moves keep it in the view.
        assert!(changed >= 20, "{changed} views show a glow");
    }

    /// [`covers`] as before M8 C4 part 4: every cell of the grid asked.
    fn covers_by_scan(world: &World, house: HouseId, view: &View, q: &ShroudQuirks) -> Vec<Cover> {
        let covered = |x: i32, y: i32| !explored(world, house, CellXY::new(x, y));
        let mut out: Vec<Cover> = world
            .cells
            .grid
            .iter()
            .filter_map(|(c, cell)| {
                let level = i32::from(cell.level);
                if !shroud::canvas_in_view((c.x, c.y), level, view.origin, view.size, q) {
                    return None;
                }
                let piece = shroud::cell_piece(covered(c.x, c.y), Covered::of(c.x, c.y, covered));
                Some(Cover {
                    cell: (c.x, c.y),
                    level,
                    shroud: piece,
                    fog: None,
                })
            })
            .collect();
        out.sort_by_key(|c| (c.cell.0 + c.cell.1, c.cell.0));
        out
    }

    /// spec: S-0110 claims 1 and 2, State and ordering, Edge cases (the covers from the band of
    /// candidate cells are the full scan's: views inside, across and outside the map's edges, of
    /// several sizes, over cells of levels −128 to 127, with quirks.shroud_on_flat_grid on and
    /// off)
    #[test]
    fn covers_of_the_view_band_match_the_full_scan() {
        let mut w = game();
        let h = HouseId(0);
        let cells: Vec<CellXY> = w.cells.grid.iter().map(|(c, _)| c).collect();
        for (i, &c) in cells.iter().enumerate() {
            let level = match i % 7 {
                0 => 0,
                1 => 4,
                2 => -3,
                3 => 127,
                4 => -128,
                5 => 12,
                _ => 1,
            };
            w.cells.grid.get_mut(c).unwrap().level = level;
        }
        let (lo, hi) = cells.iter().fold((i32::MAX, i32::MIN), |(lo, hi), c| {
            let (x, _) = glasnost_render::projection::cell_top(c.x, c.y);
            (lo.min(x), hi.max(x))
        });
        let mut nonempty = 0;
        for flat in [true, false] {
            let q = ShroudQuirks {
                shroud_on_flat_grid: flat,
            };
            for size in [(1, 1), (60, 30), (333, 177), (1920, 1080), (4000, 3000)] {
                for ox in (lo - 2000..hi + 2000).step_by(397) {
                    for oy in (-2500..3500).step_by(311) {
                        let view = View {
                            origin: (ox, oy),
                            size,
                            reference: 0,
                        };
                        let fast = covers(&w, h, &view, &q);
                        assert_eq!(
                            fast,
                            covers_by_scan(&w, h, &view, &q),
                            "flat {flat}, view {ox}, {oy}, {size:?}"
                        );
                        nonempty += usize::from(!fast.is_empty());
                    }
                }
            }
        }
        assert!(nonempty > 100, "{nonempty} views have covers");
    }

    /// spec: S-0110 Import mapping (a missing SHROUD.SHP or FOG.SHP draws no cover; the importer
    /// warns)
    #[test]
    fn missing_sprites_warn() {
        let (s, warnings) = CoverSprites::load(&Assets::default());
        assert!(s.shroud.is_none() && s.fog.is_none());
        assert_eq!(warnings.len(), 2);
    }

    #[test]
    fn dirty_rects_count_overlap_once_and_keep_accumulated_waste() {
        let size = (1200, 900);
        // The intersection is 150 × 150. The bounding box adds 5,000
        // distinct pixels, above the 4,096-pixel limit.
        let big = vec![[0, 0, 200, 200], [50, 50, 200, 200]];
        assert_eq!(coalesce_dirty_rects(big.clone(), size), big);
        assert_eq!(
            coalesce_dirty_rects(vec![[0, 0, 200, 200], [10, 10, 200, 200]], size),
            [[0, 0, 210, 210]]
        );
        // A duplicate cannot pay for two 30 × 100 gaps.
        let a = [0, 0, 100, 100];
        let b = [130, 0, 100, 100];
        let c = [260, 0, 100, 100];
        assert_eq!(
            coalesce_dirty_rects(vec![a, b, a, c], size),
            [[0, 0, 230, 100], c]
        );
    }

    #[test]
    fn dirty_rects_bound_work_before_trying_more_merges() {
        let size = (4000, 3000);
        let full = [0, 0, size.0, size.1];
        // After the candidate limit is exceeded we must not continue
        // scanning, even if a later rectangle would absorb every candidate.
        let mut separate: Vec<_> = (0..9).map(|i| [100 * i, 100 * i, 10, 10]).collect();
        separate.push([0, 0, 900, 900]);
        assert_eq!(coalesce_dirty_rects(separate, size), [full]);
        // A small number of active rectangles can still exhaust the
        // comparison budget if there are enough inputs.
        assert_eq!(
            coalesce_dirty_rects(vec![[0, 0, 10, 10]; 8192], size),
            [full]
        );
    }

    /// spec: S-0110 claims 5 and 6. The clipped part of a glow can be in
    /// view even when its far edge exceeds a signed world coordinate.
    #[test]
    fn dirty_and_scrolled_glows_clip_wide_edges_before_indexing() {
        let q = ShroudQuirks::default();
        let sprites = CoverSprites::default();
        let image = IndexedImage::new(8, 3, vec![0; 24]).unwrap();
        let glows = [
            Glow {
                image: &image,
                x: i32::MIN,
                y: i32::MAX,
            },
            Glow {
                image: &image,
                x: i32::MAX - 1,
                y: i32::MIN + 1,
            },
        ];
        let mut view = View {
            origin: (i32::MAX - 4, i32::MIN),
            size: (8, 6),
            reference: 0,
        };
        let plain = lit(&[], &[]);
        let lit_glows = lit(&[], &glows);
        let mut kept = alpha_of(plain, &view, &sprites, &q);
        let dirty = alpha_updated(&mut kept, plain, lit_glows, &view, &sprites, &q);
        assert_eq!(dirty, [[3, 1, 5, 3]]);
        assert_eq!(kept.iter().filter(|&&a| a == 0).count(), 15);
        assert_eq!(kept, alpha_of(lit_glows, &view, &sprites, &q));
        let old = view.origin;
        view.origin.0 += 2;
        let moved = alpha_moved(kept, old, lit_glows, lit_glows, &view, &sprites, &q);
        assert_eq!(moved, alpha_of(lit_glows, &view, &sprites, &q));
    }

    /// spec: S-0110 claims 5, 6, 11 and 12. Starting at 127, the first
    /// glow sets 200. Only the order with 254 before 64 saturates at 255.
    #[test]
    fn dirty_alpha_replays_overlapping_glows_when_only_their_order_changes() {
        let q = ShroudQuirks::default();
        let sprites = CoverSprites::default();
        let view = View {
            origin: (10, 20),
            size: (5, 4),
            reference: 0,
        };
        let images = [200, 254, 64].map(|v| IndexedImage::new(1, 1, vec![v]).unwrap());
        let before = images.each_ref().map(|image| Glow {
            image,
            x: view.origin.0 + 2,
            y: view.origin.1 + 1,
        });
        let mut after = before;
        after.swap(1, 2);
        let old = lit(&[], &before);
        let new = lit(&[], &after);
        let pixel = view.size.0 as usize + 2;
        let mut kept = alpha_of(old, &view, &sprites, &q);
        assert_eq!(kept[pixel], 128);

        let dirty = alpha_updated(&mut kept, old, new, &view, &sprites, &q);
        assert!(
            dirty
                .iter()
                .any(|&[x, y, w, h]| { (x..x + w).contains(&2) && (y..y + h).contains(&1) })
        );
        assert_eq!(kept[pixel], 200);
        assert_eq!(kept, alpha_of(new, &view, &sprites, &q));
    }

    /// spec: S-0110 claims 5, 6, 7 and 10: dirty-rect in-place updates
    /// match full `alpha_of` across reveals, re-covers, and glow
    /// additions, removals, moves and reorders.
    #[test]
    fn dirty_rect_alpha_updated_matches_alpha_of() {
        let w = game();
        let h = HouseId(0);
        let q = ShroudQuirks::default();
        let s = sprite();
        let ((cx, cy), view) = around(&q);
        let mid = testkit::mid(40, 0, 0);
        let mut w_opened = w.clone();
        glasnost_sim::econ::shroud::area_reveal(
            &mut w_opened,
            h,
            Pos::centre(CellXY::new(mid.x + 5, mid.y + 1), 0),
            2,
        );
        let mut w_closed = w_opened.clone();
        glasnost_sim::econ::shroud::crate_darkness(&mut w_closed, h);
        let c0 = covers(&w, h, &view, &q);
        let c1 = covers(&w_opened, h, &view, &q);
        let c2 = covers(&w_closed, h, &view, &q);
        let (ga, gb) = (glow_image(120, 80), glow_image(100, 70));
        let g1 = Glow {
            image: &ga,
            x: cx - 100,
            y: cy - 40,
        };
        let g2 = Glow {
            image: &gb,
            x: cx + 20,
            y: cy - 20,
        };
        let g1_moved = Glow {
            image: &ga,
            x: cx - 80,
            y: cy - 30,
        };
        let states: Vec<(&[Cover], Vec<Glow<'_>>)> = vec![
            (&c0, vec![]),
            (&c1, vec![]),
            (&c1, vec![g1]),
            (&c1, vec![g1, g2]),
            (&c1, vec![g2, g1]),
            (&c1, vec![g2, g1_moved]),
            (&c1, vec![g2]),
            (&c2, vec![g2]),
            (&c0, vec![]),
        ];
        let mut kept = alpha_of(lit(states[0].0, &states[0].1), &view, &s, &q);
        for pair in states.windows(2) {
            let (prev_c, prev_g) = &pair[0];
            let (next_c, next_g) = &pair[1];
            let dirty = alpha_updated(
                &mut kept,
                lit(prev_c, prev_g),
                lit(next_c, next_g),
                &view,
                &s,
                &q,
            );
            let fresh = alpha_of(lit(next_c, next_g), &view, &s, &q);
            assert_eq!(kept, fresh);
            assert!(!dirty.is_empty());
        }
        // Small reveal touches strictly less than the full view area.
        let mut partial = alpha_of(lit(&c0, &[]), &view, &s, &q);
        let dirty = alpha_updated(&mut partial, lit(&c0, &[]), lit(&c1, &[]), &view, &s, &q);
        let dirty_px: u64 = dirty
            .iter()
            .map(|r| u64::from(r[2]) * u64::from(r[3]))
            .sum();
        assert!(dirty_px < u64::from(view.size.0) * u64::from(view.size.1) / 2);
        assert_eq!(partial, alpha_of(lit(&c1, &[]), &view, &s, &q));
    }

    /// Single-pass memoized `watch_covers` produces identical covers to
    /// running `covers` followed by per-cell `sight.clear` neighbour lookups.
    #[test]
    fn single_pass_watch_covers_matches_two_pass() {
        let mut w = game();
        let h = HouseId(0);
        let mid = testkit::mid(40, 0, 0);
        let id = testkit::spawn(
            &mut w,
            glasnost_sim::rules::Kind::Vehicle,
            "CART",
            0,
            mid,
            0,
        );
        let mut sight_cells = Vec::new();
        for dy in -2..=2 {
            for dx in -2..=2 {
                if let Some(i) = w.cells.idx(CellXY::new(mid.x + dx, mid.y + dy)) {
                    sight_cells.push(i as u32);
                }
            }
        }
        w.obj_mut(id).unwrap().econ.sight.sight = Some(glasnost_sim::econ::shroud::Applied {
            owner: Some(h),
            houses: vec![h],
            cells: sight_cells,
        });
        let q = ShroudQuirks::default();
        let (_, view) = around(&q);
        let sight = crate::mapview::watch::Sight::new(&w, h, true);
        let fast = watch_covers(&w, &sight, &view);
        let mut ref_covers = covers(&w, h, &view, &q);
        let dim = |x, y| !sight.clear(&w, CellXY::new(x, y));
        for c in &mut ref_covers {
            let (x, y) = c.cell;
            c.fog = Some(shroud::cell_piece(dim(x, y), Covered::of(x, y, dim)));
        }
        assert_eq!(fast, ref_covers);
        assert!(fast.iter().any(|c| c.fog == Some(0)));
        assert!(fast.iter().any(|c| c.fog == Some(FULL_COVER)));
        assert!(fast.iter().any(|c| matches!(c.fog, Some(1..=14 | 16..=46))));
    }
    /// spec: S-0110 claims 1, 2, 4 and 5. Exercise a mix of full and
    /// transparent pieces in the same 1080p view, with and without live fog.
    #[test]
    #[ignore = "timing probe, run in release with --ignored --nocapture"]
    fn probe_cover_build_and_alpha() {
        use crate::mapview::watch::Sight;
        use std::hint::black_box;
        use std::time::Instant;

        let neighbourhoods: [_; 256] = std::array::from_fn(|bits| Covered {
            n: bits & 1 != 0,
            e: bits & 2 != 0,
            s: bits & 4 != 0,
            w: bits & 8 != 0,
            nw: bits & 16 != 0,
            ne: bits & 32 != 0,
            se: bits & 64 != 0,
            sw: bits & 128 != 0,
        });
        let start = Instant::now();
        for _ in 0..16_384 {
            for &n in black_box(&neighbourhoods) {
                black_box(shroud::piece(n));
            }
        }
        println!(
            "shroud piece: {:.3} ns",
            start.elapsed().as_secs_f64() * 1e9 / (16_384.0 * 256.0)
        );
        let mut w = testkit::game_with(&testkit::ruleset(), 96, 3);
        let h = HouseId(0);
        let q = ShroudQuirks::default();
        let art = sprite();
        let centre = testkit::mid(96, 0, 0);
        let (x, y) = canvas_origin((centre.x, centre.y), 0, &q);
        let view = View {
            origin: (x - 930, y - 525),
            size: (1920, 1080),
            reference: 0,
        };
        // A broad explored patch and an active satellite give sight a
        // real boundary where it meets unexplored cells.
        for dx in [-10, 0, 10] {
            for dy in [-10, 0, 10] {
                let p = Pos::centre(testkit::mid(96, dx, dy), 0);
                glasnost_sim::econ::shroud::area_reveal(&mut w, h, p, 10);
            }
        }
        w.econ.shroud.houses[0].as_mut().unwrap().spy_sat = true;
        let sight = Sight::new(&w, h, true);
        let pieces = covers(&w, h, &view, &q);
        let explored = pieces.iter().filter(|c| c.shroud != FULL_COVER).count();
        assert!(explored > 0 && explored < pieces.len());
        println!(
            "cover count {}, partially or fully open {explored}",
            pieces.len()
        );
        for fog in [false, true] {
            let start = Instant::now();
            for _ in 0..512 {
                if fog {
                    black_box(watch_covers(&w, &sight, &view));
                } else {
                    black_box(covers(&w, h, &view, &q));
                }
            }
            println!(
                "cover fog={fog}: {:.3} us",
                start.elapsed().as_secs_f64() * 1e6 / 512.0
            );
        }
        let start = Instant::now();
        for _ in 0..128 {
            black_box(alpha_of(lit(&pieces, &[]), &view, &art, &q));
        }
        println!(
            "full alpha: {:.3} us",
            start.elapsed().as_secs_f64() * 1e6 / 128.0
        );
    }
}
