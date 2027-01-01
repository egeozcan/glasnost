//! The live game's radar map in the viewer (S-0410, drawn by our M5a
//! placeholder sidebar): the point grid, the radar image and the terrain
//! picture are worked out once per game, the arrivals are observed after
//! every tick, and the pixels are composed for the controlled house when the
//! sidebar draws. The point colours follow claim 9's precedence table for
//! the game's first picture: terrain objects, every cell an intact high
//! bridge marks (S-0211 claim 15), resources and other overlays (with the
//! frame radar colour that claim 17 says each image frame entry of the
//! sprite file stores), list position 239 and the tile colour.
//!
//! The cell each pixel shows (F3) is pure in the grid, the image and
//! `quirks.radar_pixel_cell_shift`, so it is worked out once per game too:
//! [`minimap::compose_kept`] gives [`minimap::compose`]'s pixels with those cells kept
//! (M8 step C4 part 3: worked out afresh for every pixel of every tick it was
//! most of a late frame's interface time).
//!
//! `Layers` keeps a player's terrain and shroud between compositions
//! (render perf batch RP11, #137). Only pixels with changed inputs need
//! another shroud test. A watched house has separate `WatchLayers` so
//! its explored terrain can also reflect active sight (S-0409). Each
//! composition places the current objects over the retained terrain.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use glasnost_map::{CellXY, Footprint, Theater};
use glasnost_rules::sim_econ::EconFields;
use glasnost_sim::combat::damage::HitResult;
use glasnost_sim::combat::effects::Effect;
use glasnost_sim::econ::minimap::{
    self, Arrivals, Bits, Grid, Image, PointSource, RadarColour, Rgb, View,
};
use glasnost_sim::econ::{radar, shroud, victory};
use glasnost_sim::rules::{Kind, SimRules};
use glasnost_sim::world::{HouseId, Layer, Object, ObjectId, Pos, World};

/// The radar map's size in pixels (S-0410 Constants).
pub const SIZE: (i32, i32) = (140, 108); // spec: S-0410 Constants (radar map 140 × 108 pixels)

/// Bits per channel of our display surface after S-0103's 16-bit step:
/// 5, 6 and 5 (S-0410 Terms).
pub(crate) const DISPLAY_BITS: Bits = Bits([5, 6, 5]); // spec: S-0410 Terms (5 bits red, 6 green, 5 blue)

/// The colour of a house index the colour list lacks (our placeholder).
const NO_HOUSE_COLOUR: Rgb = [160, 160, 160]; // nocite: placeholder colour of our viewer

/// The two game-wide flash rules values of S-0410 claim 10, in ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FlashTimes {
    /// The flash frame time *F*.
    pub frame: i32,
    /// The combat flash time *C* a countdown starts at (claim 16).
    pub combat: i32,
}

impl Default for FlashTimes {
    /// The values of rules without either entry.
    fn default() -> Self {
        Self {
            frame: 7,   // spec: S-0410 Import mapping (FlashFrameTime absent: 7)
            combat: 21, // spec: S-0410 Import mapping (RadarCombatFlashTime absent: 21)
        }
    }
}

impl FlashTimes {
    /// The flash times of a ruleset's game-wide values (S-0410 Import
    /// mapping: `[General] FlashFrameTime` and `RadarCombatFlashTime`, each
    /// at its absent value when the rules lack it).
    pub fn of(general: &glasnost_rules::sim_econ::EconGeneral) -> Self {
        let absent = Self::default();
        Self {
            frame: general.flash_frame_time.unwrap_or(absent.frame),
            combat: general.radar_combat_flash_time.unwrap_or(absent.combat),
        }
    }
}

/// The image frame entries of each overlay type's loaded sprite, by the
/// type's list position ([`super::load::Loaded::overlay_sprites`]).
pub type OverlaySprites = BTreeMap<u8, Vec<glasnost_fmt::shp::ShpFrame>>;

/// Session stamps for the canonical world and the observer's current sight.
type WatchRevisions = (u64, u64);
type FoundationOffsets = super::FastHashMap<(i32, i32), Vec<(i32, i32)>>;
type WatchObjPixels = super::FastHashMap<ObjectId, (i32, i32, (i32, i32))>;

/// Client-only upload identity. Replacing a radar must also invalidate the
/// previous picture, even when both radars have seen the same ticks.
fn next_picture_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

/// One unique legal map cell referenced by the watch radar, paired with its
/// grid index and last observed `(level, slope)`.
struct GroundTrack {
    cell: CellXY,
    idx: usize,
    ground: Option<(i8, u8)>,
}

/// The radar state of one game.
pub struct Radar {
    picture_revision: u64,
    grid: Grid,
    img: Image,
    terrain: Vec<Rgb>,
    arrivals: Arrivals,
    /// The flash rules values (S-0410 claim 10).
    flash_times: FlashTimes,
    /// The tick number each object's radar flash countdown last started
    /// at (S-0410 claim 16), kept while it runs.
    flashes: BTreeMap<ObjectId, i32>,
    /// Each house's colour, by house index (S-0410 claim 8).
    colours: Vec<Rgb>,
    /// The neutral fallback colour (S-0410 claim 8, S-0516 claim 38).
    neutral: Rgb,
    /// The cell shown at each pixel of the image, row-major ([`minimap::pixel_cells`]).
    cells: Arc<[CellXY]>,
    /// The `quirks.radar_pixel_cell_shift` that `cells` were worked out with.
    shift: bool,
    /// Precomputed terrain colours at [`DISPLAY_BITS`], row-major (length `img.width * img.height`).
    plain: Vec<RadarColour>,
    /// Precomputed halved terrain colours at [`DISPLAY_BITS`], row-major.
    halved: Vec<RadarColour>,
    /// Cached relative pixel offsets from `(0, 0)` for each building foundation `(w, h)` (S-0410 F8).
    foundation_offsets: RefCell<FoundationOffsets>,
    /// Cached unclamped F4 radar pixels by object id & `(pos.x, pos.y)` so
    /// stationary objects and buildings skip repeated softfloat projection.
    watch_obj_pixels: RefCell<WatchObjPixels>,
    /// Reusable pixel-colour scratch buffer for [`Radar::rgba_into`] / [`Radar::watch_rgba_into`].
    scratch_pixels: RefCell<Vec<RadarColour>>,
    /// The layers of the last picture (render perf batch RP11, #137).
    kept: RefCell<Option<Layers>>,
    /// The kept base layer of the last watch-perspective picture.
    watch_kept: RefCell<Option<WatchLayers>>,
}

impl Radar {
    /// The radar of a game, from each cell's tile radar colour (S-0010
    /// claim 20), with each house's colour by house index
    /// ([`super::load::Loaded::house_radar_colours`]); `None` when the map
    /// has no usable cell. `neutral` is the fixed neutral fallback colour
    /// of an ownerless radar object and of a disguise without a disguise
    /// house ([`super::load::Loaded::neutral_radar_colour`]).
    ///
    /// No overlay type has a loaded sprite here; [`Radar::new_with`] takes
    /// the sprites of those that have one.
    pub fn new(
        w: &World,
        theater: Theater,
        tile_colours: &BTreeMap<CellXY, Rgb>,
        colours: Vec<Rgb>,
        neutral: Rgb,
    ) -> Option<Self> {
        Self::new_with(
            w,
            theater,
            tile_colours,
            &OverlaySprites::new(),
            colours,
            neutral,
        )
    }

    /// [`Radar::new`] where the overlay types at the list positions in
    /// `overlay_sprites` have a loaded sprite with those image frame
    /// entries ([`super::load::Loaded::overlay_sprites`]).
    pub fn new_with(
        w: &World,
        theater: Theater,
        tile_colours: &BTreeMap<CellXY, Rgb>,
        overlay_sprites: &OverlaySprites,
        colours: Vec<Rgb>,
        neutral: Rgb,
    ) -> Option<Self> {
        let grid = minimap::grid(w)?;
        let img = minimap::image(&grid);
        let snow = theater == Theater::Snow;
        // spec: S-0410 Terms (a radar point that no usable cell covers has the point colour (0, 0, 0))
        let mut points = vec![[0u8; 3]; (grid.w.max(0) * grid.n.max(0)) as usize];
        for (c, _) in w.cells.grid.iter() {
            if !w.cells.usable(c) {
                continue;
            }
            let tile = PointSource::Tile {
                colour: tile_colours.get(&c).copied(),
                snow,
            };
            let colour = minimap::point_colour(point_source(w, c, tile, overlay_sprites));
            for (u, v) in minimap::cell_points(grid.a, grid.b, grid.lw, c) {
                if (0..grid.w).contains(&u) && (0..grid.n).contains(&v) {
                    points[(v * grid.w + u) as usize] = colour;
                }
            }
        }
        let terrain = minimap::terrain_picture(&grid, &img, &points);
        let shift = w.rules().quirks.radar_pixel_cell_shift;
        let cells = minimap::pixel_cells(&grid, &img, shift);
        let size = (img.width.max(0) * img.height.max(0)) as usize;
        let mut plain: Vec<RadarColour> = terrain
            .iter()
            .map(|&t| minimap::radar_colour(t, DISPLAY_BITS))
            .collect();
        plain.resize(size, [0, 0, 0]);
        let halved: Vec<RadarColour> = plain.iter().map(|&c| minimap::halved(c)).collect();
        Some(Self {
            picture_revision: next_picture_revision(),
            grid,
            img,
            terrain,
            arrivals: Arrivals::default(),
            flash_times: FlashTimes::default(),
            flashes: BTreeMap::new(),
            colours,
            neutral,
            cells: cells.into(),
            shift,
            plain,
            halved,
            foundation_offsets: RefCell::new(FoundationOffsets::default()),
            watch_obj_pixels: RefCell::new(WatchObjPixels::default()),
            scratch_pixels: RefCell::new(Vec::new()),
            kept: RefCell::new(None),
            watch_kept: RefCell::new(None),
        })
    }

    /// Changes when the radar's own picture inputs may have changed.
    /// Drawing and warming the layer caches leave this revision alone.
    pub(crate) fn picture_revision(&self) -> u64 {
        self.picture_revision
    }

    /// S-0410 F3 depends on the current world's shift. A watch layer keeps
    /// this mapping for as long as it keeps that world's rules.
    fn cells_for(&self, w: &World) -> Arc<[CellXY]> {
        let shift = w.rules().quirks.radar_pixel_cell_shift;
        if shift == self.shift {
            Arc::clone(&self.cells)
        } else {
            minimap::pixel_cells(&self.grid, &self.img, shift).into()
        }
    }

    // spec: S-0410 F2, F4. Scaling a narrow map can truncate one axis
    // to zero. There is then no edge pixel to clamp an own unit to.
    fn has_pixels(&self) -> bool {
        self.img.width > 0 && self.img.height > 0
    }

    /// Observes the arrivals after a tick (S-0410 claim 8); a watch game
    /// (`None`) keeps none, as [`Radar::watch_pixels`] reads no arrival.
    pub fn observe(&mut self, w: &World, house: Option<HouseId>) {
        self.picture_revision = next_picture_revision();
        match house {
            Some(h) if self.has_pixels() => self.arrivals.observe(w, h, &self.grid, &self.img),
            _ => self.arrivals.at.clear(),
        }
    }

    /// The arrivals observed so far (S-0410 claim 8).
    pub fn arrivals(&self) -> &Arrivals {
        &self.arrivals
    }

    /// Observes into `arrivals`, kept apart from the radar's own, after a
    /// tick of another copy of the game (design: render (#482): a rejoined
    /// game's history replayed beside it).
    pub fn observe_into(&self, arrivals: &mut Arrivals, w: &World, house: HouseId) {
        if self.has_pixels() {
            arrivals.observe(w, house, &self.grid, &self.img);
        } else {
            arrivals.at.clear();
        }
    }

    /// Puts `arrivals` in place of the radar's own (design: render (#482):
    /// those of a replayed history that met the game).
    pub fn adopt_arrivals(&mut self, arrivals: Arrivals) {
        self.picture_revision = next_picture_revision();
        self.arrivals = arrivals;
    }

    /// Uses the rules' flash times (S-0410 claim 10 and Import mapping);
    /// a new radar has their absent values.
    pub fn set_flash_times(&mut self, times: FlashTimes) {
        self.picture_revision = next_picture_revision();
        self.flash_times = times;
    }

    /// Starts the countdowns of the hits that the tick just run on `w`
    /// reported in `effects`, and drops the countdowns that have ended
    /// (S-0410 claim 16).
    ///
    /// Whoever owns the object, its countdown starts and runs; only the
    /// shown house's objects are drawn inverted (claim 10).
    pub fn count_flashes(&mut self, effects: &[Effect], w: &World) {
        self.picture_revision = next_picture_revision();
        // spec: S-0410 claim 16 (a hit lands while its tick runs with the tick number n), S-0201 claim 1 (the tick number grows by 1 at the end of every tick but the final one, which the ticks run count)
        let n = glasnost_sim::tick::ticks_run(w) - 1;
        for e in effects {
            if let Effect::Hit { id, result, .. } = e
                && starts_flash(*result)
            {
                // spec: S-0410 claim 16 (a start while the countdown runs sets it to the full time again)
                self.flashes.insert(*id, n);
            }
        }
        self.drop_ended(w);
    }

    /// Starts the countdown of each object in `ids` in the frames drawn
    /// now, between ticks (S-0410 claim 16: a *select group* press that
    /// is not a repeat, for the members of the group the local player owns
    /// on the map).
    pub fn start_flashes(&mut self, ids: &[ObjectId], w: &World) {
        self.picture_revision = next_picture_revision();
        for &id in ids {
            // spec: S-0410 claim 16 (a press is handled between ticks, so a frame drawn before the next tick has t = C)
            self.flashes.insert(id, w.tick);
        }
        self.drop_ended(w);
    }

    /// Drops the countdowns that have ended in the frames drawn now.
    fn drop_ended(&mut self, w: &World) {
        let combat = self.flash_times.combat;
        self.flashes
            .retain(|_, s| flash_left(combat, *s, w.tick) >= 1);
    }

    /// Puts `colours` in place of the houses' radar colours (tests whose
    /// synthetic import gives every house one placeholder colour).
    #[cfg(test)]
    pub(crate) fn set_house_colours(&mut self, colours: Vec<Rgb>) {
        self.picture_revision = next_picture_revision();
        self.colours = colours;
        *self.kept.borrow_mut() = None;
        *self.watch_kept.borrow_mut() = None;
    }

    /// The terrain picture: each radar image pixel's colour before shroud
    /// and objects (S-0410 claim 5), row-major.
    #[cfg(test)]
    pub(crate) fn terrain_colours(&self) -> &[Rgb] {
        &self.terrain
    }

    /// The remaining flash countdown of `id` in the frames drawn now on
    /// `w`, 0 when it does not run.
    #[cfg(test)]
    pub(crate) fn flash_of(&self, id: ObjectId, w: &World) -> i32 {
        self.remaining(id, w.tick)
    }

    /// The remaining countdown *t* of `id` in a frame drawn at tick
    /// number `m`, 0 when it does not run (S-0410 claim 16).
    fn remaining(&self, id: ObjectId, m: i32) -> i32 {
        self.flashes
            .get(&id)
            .map_or(0, |&s| flash_left(self.flash_times.combat, s, m).max(0))
    }

    /// Ends every flash (design: render (#475): a game the radar did not
    /// see tick, whose hits it does not know).
    pub fn end_flashes(&mut self) {
        self.picture_revision = next_picture_revision();
        self.flashes.clear();
    }

    /// The radar map of `house` as RGBA pixels of [`SIZE`]: black outside
    /// the radar image, and all black while the house has no radar
    /// (S-0410 claim 1). With no house (a watch game) it is the whole map
    /// with every object, by [`Radar::watch_pixels`].
    pub fn rgba(&self, w: &World, house: Option<HouseId>) -> Vec<u8> {
        let mut out = Vec::new();
        self.rgba_into(w, house, &mut out);
        out
    }

    /// Writes [`Radar::rgba`] into `out`, reusing its allocation across ticks.
    pub fn rgba_into(&self, w: &World, house: Option<HouseId>, out: &mut Vec<u8>) {
        self.rgba_by_into(w, house, out, |view, buf| {
            if self.shift != w.rules().quirks.radar_pixel_cell_shift {
                *buf = minimap::compose(
                    w,
                    view,
                    &self.arrivals,
                    &self.grid,
                    &self.img,
                    &self.terrain,
                );
                return;
            }
            let mut kept = self.kept.borrow_mut();
            match kept.as_mut() {
                Some(l) if l.fits(self, w, view) => l.update(self, w),
                _ => *kept = Some(Layers::new(self, w, view)),
            }
            if let Some(l) = kept.as_ref() {
                l.picture_into(self, w, view, &self.arrivals, buf);
            } else {
                buf.clear();
            }
        });
    }

    /// [`Radar::rgba`] by the simulation's [`minimap::compose_kept`], with
    /// nothing kept between pictures: the equivalence tests' old form.
    #[cfg(test)]
    pub(crate) fn rgba_composed(&self, w: &World, house: Option<HouseId>) -> Vec<u8> {
        let mut out = Vec::new();
        self.rgba_by_into(w, house, &mut out, |view, buf| {
            *buf = minimap::compose_kept(
                w,
                view,
                &self.arrivals,
                &self.grid,
                &self.img,
                &self.terrain,
                &self.cells_for(w),
            );
        });
        out
    }

    /// Clears `out` to opaque black of [`SIZE`], reusing its capacity.
    fn reset_rgba(out: &mut Vec<u8>) {
        let (mw, mh) = SIZE;
        let len = (mw * mh * 4) as usize;
        out.resize(len, 0);
        for px in out.as_chunks_mut::<4>().0 {
            *px = [0, 0, 0, 255];
        }
    }

    /// [`Radar::rgba_into`] with the radar image of a shown house composed by
    /// `compose`.
    fn rgba_by_into(
        &self,
        w: &World,
        house: Option<HouseId>,
        out: &mut Vec<u8>,
        compose: impl FnOnce(&View, &mut Vec<RadarColour>),
    ) {
        Self::reset_rgba(out);
        if !self.has_pixels() {
            self.scratch_pixels.borrow_mut().clear();
            return;
        }
        let Some(house) = house else {
            let mut buf = self.scratch_pixels.borrow_mut();
            self.watch_picture_into(w, None, &mut buf);
            self.blit(&buf, out);
            return;
        };
        if !radar::available(w, house) {
            return;
        }
        // spec: S-0410 claim 8 (a shown object in its owner's house colour)
        let colour = |h: HouseId| {
            self.colours
                .get(usize::from(h.0))
                .copied()
                .unwrap_or(NO_HOUSE_COLOUR)
        };
        // spec: S-0410 claims 10 and 16 (an object's remaining flash countdown in the frame drawn at the world's tick number; 0 when it does not run)
        let flash = |id: ObjectId| self.remaining(id, w.tick);
        let view = View {
            house,
            house_colour: &colour,
            neutral: self.neutral,
            flash: &flash,
            // spec: S-0410 claim 10 and Import mapping (the flash frame time F)
            flash_frame_time: self.flash_times.frame,
            bits: DISPLAY_BITS,
            // spec: S-0410 claim 6 (the radar shares S-0110's quirks.shroud_on_flat_grid)
            on_flat_grid: glasnost_render::shroud::ShroudQuirks::default().shroud_on_flat_grid,
        };
        let mut buf = self.scratch_pixels.borrow_mut();
        compose(&view, &mut buf);
        self.blit(&buf, out);
    }

    /// Copies the centred radar image into the opaque map of [`SIZE`].
    fn blit(&self, pixels: &[minimap::RadarColour], out: &mut [u8]) {
        // spec: S-0410 F2. The image fits the map on both axes. Clip the
        // destination once per row so the inner loop only converts colour.
        if !self.has_pixels() {
            return;
        }
        let width = self.img.width as usize;
        let left = self.img.left as usize;
        let (rgba, _) = out.as_chunks_mut::<4>();
        let (rows, _) = rgba.as_chunks_mut::<{ SIZE.0 as usize }>();
        let rows = rows
            .iter_mut()
            .skip(self.img.top as usize)
            .take(self.img.height as usize);
        let [red, green, blue] = DISPLAY_BITS.0;
        for (src, row) in pixels.chunks(width).zip(rows) {
            for (&[r, g, b], pixel) in src.iter().zip(&mut row[left..]) {
                // spec: S-0410 Terms. Restore the channel's high bits.
                *pixel = [
                    (r << (8 - red)) as u8,
                    (g << (8 - green)) as u8,
                    (b << (8 - blue)) as u8,
                    255,
                ];
            }
        }
    }

    /// The radar image of a watch game, row-major.
    ///
    /// design: watch mode (lead request 2026-11-02, an extra not in the
    /// original): no house is shown, so nothing is shrouded and no gap
    /// field halves a pixel; every point shows its terrain colour. Each
    /// radar object is shown as its own house sees it: on the map, inside
    /// the image, not of an invisible type, and not insignificant unless
    /// radar-visible or owned by an active country (the tests of S-0410
    /// claim 7 that do not depend on the shown house). A building takes its
    /// F8 pixel set and anything else its F4 pixel unclamped. Where several
    /// objects meet at one pixel, the one with the highest object id is
    /// shown (our order: the radar's arrival order is kept per house).
    pub fn watch_pixels(&self, w: &World) -> Vec<minimap::RadarColour> {
        let mut out = Vec::new();
        self.watch_picture_into(w, None, &mut out);
        out
    }

    /// design: watch mode. A perspective still has a radar without a
    /// radar building. No arrival or flash history crosses between players.
    #[cfg(test)]
    pub(crate) fn watch_rgba(&self, w: &World, sight: &super::watch::Sight) -> Vec<u8> {
        let mut out = Vec::new();
        self.watch_rgba_into(w, sight, None, &mut out);
        out
    }

    /// Writes `Radar::watch_rgba` into `out`, reusing its allocation and
    /// cached watch base layer. A session supplies both the world and sight
    /// revisions so an unchanged picture needs no ground or shroud checks.
    /// Other callers omit the revisions and the layers check every input.
    pub(crate) fn watch_rgba_into(
        &self,
        w: &World,
        sight: &super::watch::Sight,
        revisions: Option<WatchRevisions>,
        out: &mut Vec<u8>,
    ) {
        Self::reset_rgba(out);
        let mut buf = self.scratch_pixels.borrow_mut();
        self.watch_picture_into(w, Some((sight, revisions)), &mut buf);
        self.blit(&buf, out);
    }

    fn watch_picture_into(
        &self,
        w: &World,
        sight: Option<(&super::watch::Sight, Option<WatchRevisions>)>,
        out: &mut Vec<RadarColour>,
    ) {
        out.clear();
        if !self.has_pixels() {
            return;
        }
        let mut watch_guard = self.watch_kept.borrow_mut();
        if let Some((s, revisions)) = sight {
            match watch_guard.as_mut() {
                Some(wl) if wl.fits(self, w, s) => wl.update(self, w, s, revisions),
                _ => *watch_guard = Some(WatchLayers::new(self, w, s, revisions)),
            }
            let wl = watch_guard.as_ref().expect("just initialized");
            out.extend_from_slice(&wl.base);
        } else {
            out.extend_from_slice(&self.plain);
        }
        let wl = watch_guard.as_ref();
        let mut offsets_map = self.foundation_offsets.borrow_mut();
        let mut obj_px = self.watch_obj_pixels.borrow_mut();
        if obj_px.len() > w.objects.len().saturating_mul(2).max(256) {
            obj_px.retain(|id, _| w.objects.contains_key(id));
        }

        // The objects in id order, a later one painting over an earlier.
        for o in w.objects.non_terrain_values() {
            if !watch_listed(w, o) {
                continue;
            }
            if let Some((s, _)) = sight {
                if !s.radar(w, o) {
                    continue;
                }
                let own = o.owner == Some(s.house);
                // spec: S-0410 claim 7 (discovery, shroud point test, cloak, radar-invisible)
                if own {
                    if !shroud::discovered(w, s.house, o.id) {
                        continue;
                    }
                } else {
                    if !w.cells.usable(o.pos.cell())
                        || shroud::point_shrouded_on(w, s.house, o.pos, true)
                    {
                        continue;
                    }
                    if glasnost_sim::combat::veterancy::has_ability(
                        w,
                        o.id,
                        glasnost_sim::combat::data::Ability::RadarInvisible,
                    ) {
                        continue;
                    }
                }
                // spec: S-0410 claim 7. Check type and ownership once here.
                // The shroud of each covered pixel is tested below.
                if !shown(w, s.house, o.id, false) {
                    continue;
                }
            }
            // spec: S-0410 claim 8 (a shown object in its owner's house colour; the neutral colour without an owner)
            // spec: S-0516 claim 38 (the apparent house for a disguise)
            let owner = sight.map_or(o.owner, |(s, _)| {
                glasnost_sim::cloak::view::radar_house(w, o.id, Some(s.house))
            });
            let c = owner.map_or(self.neutral, |h| {
                self.colours
                    .get(usize::from(h.0))
                    .copied()
                    .unwrap_or(NO_HOUSE_COLOUR)
            });
            let rc = minimap::radar_colour(c, DISPLAY_BITS);
            let mut paint = |p: i32, q: i32| {
                // spec: S-0410 F8 (pixels outside the radar image are omitted, never clamped)
                if !(0..self.img.width).contains(&p) || !(0..self.img.height).contains(&q) {
                    return;
                }
                let i = (q * self.img.width + p) as usize;
                if let Some((s, _)) = sight
                    && o.owner != Some(s.house)
                    && let Some(wl) = wl
                    && (wl.shrouded[i] || !wl.clear[i])
                {
                    return;
                }
                out[i] = rc;
            };
            let raw_px = if let Some(slot) = obj_px.get_mut(&o.id) {
                if slot.0 == o.pos.x && slot.1 == o.pos.y {
                    slot.2
                } else {
                    let computed =
                        minimap::object_pixel(&self.grid, &self.img, o.pos.x, o.pos.y, false);
                    *slot = (o.pos.x, o.pos.y, computed);
                    computed
                }
            } else {
                let computed =
                    minimap::object_pixel(&self.grid, &self.img, o.pos.x, o.pos.y, false);
                obj_px.insert(o.id, (o.pos.x, o.pos.y, computed));
                computed
            };
            if o.kind == Kind::Building {
                // spec: S-0410 F8 (around the unclamped F4 pixel of its stored position)
                let offsets = offsets_map
                    .entry(o.foundation)
                    .or_insert_with(|| minimap::building_pixels(&self.img, (0, 0), o.foundation));
                for &(dp, dq) in offsets.iter() {
                    paint(raw_px.0 + dp, raw_px.1 + dq);
                }
            } else {
                let clamp = sight.is_some_and(|(s, _)| o.owner == Some(s.house));
                let (p, q) = if clamp {
                    (
                        raw_px.0.clamp(0, self.img.width - 1),
                        raw_px.1.clamp(0, self.img.height - 1),
                    )
                } else {
                    raw_px
                };
                paint(p, q);
            }
        }
    }

    /// An order or beacon's position within the radar image.
    pub(crate) fn marker_pixel(&self, pos: Pos) -> Option<(i32, i32)> {
        // spec: S-0410 F4 (the unclamped pixel)
        let (x, y) = minimap::object_pixel(&self.grid, &self.img, pos.x, pos.y, false);
        ((0..self.img.width).contains(&x) && (0..self.img.height).contains(&y))
            .then_some((x + self.img.left, y + self.img.top))
    }

    /// The radar image's rectangle in the radar map: left, top, width,
    /// height (S-0410 F2).
    pub fn image_rect(&self) -> (i32, i32, i32, i32) {
        (self.img.left, self.img.top, self.img.width, self.img.height)
    }

    /// The outline of the battlefield view on the radar map (S-0410 claim
    /// 11: the outline that marks the battlefield view's part of the map is
    /// drawn over the radar map), in radar map pixels: the left, top, right
    /// and bottom edges, unclipped (the drawing clips them to the image).
    /// `origin` and `size` are the view's top-left world pixel and its size
    /// (S-0101 F3).
    ///
    /// design: the view's corners are taken at height level 0 and placed
    /// by F4, as an object at that ground point would be; the outline's
    /// look and the height it reads are not specified ("other details
    /// belong to the interface specs").
    pub fn view_outline(&self, origin: (i32, i32), size: (i32, i32)) -> (i32, i32, i32, i32) {
        let corner = |px: i32, py: i32| {
            let (px, py) = (i64::from(px), i64::from(py));
            // The inverse of S-0101 F1 at height 0: 30(X − Y) = 256 px and
            // 15(X + Y) = 256 py, so X = (128 px + 256 py) / 30 and
            // Y = (256 py − 128 px) / 30.
            let x = (128 * px + 256 * py).div_euclid(30);
            let y = (256 * py - 128 * px).div_euclid(30);
            let (p, q) = minimap::object_pixel(&self.grid, &self.img, x as i32, y as i32, false);
            (p + self.img.left, q + self.img.top)
        };
        let (l, t) = corner(origin.0, origin.1);
        let (r, b) = corner(origin.0 + size.0, origin.1 + size.1);
        (l, t, r, b)
    }

    /// The cell a click on radar map pixel (x, y) names (S-0410 F3), when
    /// it is inside the radar image.
    pub fn cell_at(&self, w: &World, x: i32, y: i32) -> Option<CellXY> {
        let (p, q) = (x - self.img.left, y - self.img.top);
        if !(0..self.img.width).contains(&p) || !(0..self.img.height).contains(&q) {
            return None;
        }
        let shift = w.rules().quirks.radar_pixel_cell_shift;
        Some(minimap::cell_at_pixel(&self.grid, &self.img, p, q, shift))
    }
}

/// Whether a hit with the reported `result` (S-0302 claim 12) starts its
/// object's radar flash countdown (S-0410 claim 16). The simulation reports
/// no hit that S-0302 claim 8 stops before its health stage and no berserk
/// hit, so those start nothing either.
fn starts_flash(result: HitResult) -> bool {
    // spec: S-0410 claim 16 (unchanged, now yellow, now red and now dead start it; unaffected and post-mortem start nothing; the reported result decides, not the change of health)
    matches!(
        result,
        HitResult::Unchanged | HitResult::NowYellow | HitResult::NowRed | HitResult::NowDead
    )
}

/// The remaining countdown *t* of a countdown of combat flash time `combat`
/// started at tick number `s`, in a frame drawn at tick number `m`: it
/// runs while *t* ≥ 1 (S-0410 claim 16). With `combat` ≤ 0 it never runs.
fn flash_left(combat: i32, s: i32, m: i32) -> i32 {
    // spec: S-0410 claim 16 (t = C − (m − s))
    let t = i64::from(combat) - (i64::from(m) - i64::from(s));
    t.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32
}

/// Whether a watch game's radar shows an object ([`Radar::watch_pixels`]):
/// S-0410 claim 7's tests that do not depend on the shown house.
fn watch_listed(w: &World, o: &Object) -> bool {
    // spec: S-0410 Terms (only radar objects: infantry, vehicles, aircraft, buildings)
    if o.kind == Kind::Terrain {
        return false;
    }
    let (econ, insignificant) = type_fields(w, o);
    // spec: S-0410 Import mapping (Invisible, RadarVisible, Insignificant absent: no)
    let invisible = econ.and_then(|e| e.invisible).unwrap_or(false);
    // spec: S-0410 claim 7 (on the map, not inside a transport or building, type not invisible)
    if !o.on_map || invisible {
        return false;
    }
    !hidden_insignificant(w, o, econ, insignificant)
}

/// An object type's economy fields and its insignificant flag (S-0410
/// Import mapping); none for a terrain object or a type the rules lack.
fn type_fields<'w>(w: &'w World, o: &Object) -> (Option<&'w EconFields>, Option<bool>) {
    let r = w.rules();
    match o.kind {
        Kind::Terrain => (None, None),
        Kind::Building => match r.buildings.get(o.type_index as usize) {
            Some(b) => (Some(&b.raw.econ), b.raw.combat.insignificant),
            None => (None, None),
        },
        _ => match r.unit(o.kind, o.type_index) {
            Some(u) => (Some(&u.raw.econ), u.raw.combat.insignificant),
            None => (None, None),
        },
    }
}

/// Whether claim 7's insignificance test leaves the object off the radar.
fn hidden_insignificant(
    w: &World,
    o: &Object,
    econ: Option<&EconFields>,
    insignificant: Option<bool>,
) -> bool {
    // spec: S-0410 Import mapping (RadarVisible, Insignificant absent: no)
    let radar_visible = econ.and_then(|e| e.radar_visible).unwrap_or(false);
    // spec: S-0410 claim 7 (insignificant, unless radar-visible or owned by a house whose country is not passive)
    if insignificant.unwrap_or(false) && !radar_visible {
        let active_owner = o.owner.is_some_and(|ow| {
            w.houses
                .get(usize::from(ow.0))
                .and_then(|h| w.rules().countries.get(h.country as usize))
                .is_some_and(|c| !c.passive)
        });
        return !active_owner;
    }
    false
}

/// The coordinate range of the point test's candidate cells (S-0110 Edge
/// cases); a candidate outside it may wrap (`quirks.shroud_point_cell_wrap`).
const POINT_CELL_RANGE: std::ops::RangeInclusive<i32> = 0..=511; // spec: S-0110 Edge cases (the coordinate range 0 … 511)

/// The pixels that read each shroud state, by dense cell index (the last
/// index is the state that the cells that are not legal share, S-0409
/// claim 14): `of[starts[j]..starts[j + 1]]` for index *j*.
struct Readers {
    starts: Vec<u32>,
    of: Vec<u32>,
    /// Pixels with a candidate that may wrap, recomposed every update.
    volatile: Vec<u32>,
}

impl Readers {
    /// Finds the pixels each shroud state is read by, and the pixels whose
    /// candidates may wrap.
    fn new(cells: &[CellXY], w: &World, on_flat_grid: bool, watch: bool) -> Self {
        let shared = w.cells.grid.len();
        let quirk = w.rules().quirks.shroud_negative_odd_pair;
        let mut pairs: Vec<(u32, u32)> = Vec::new();
        let mut volatile = Vec::new();
        for (i, &c) in cells.iter().enumerate() {
            // The observer also reads the pixel's own cell for explored
            // and live fog, even when the point test reads another cell.
            if watch {
                pairs.push((w.cells.idx(c).unwrap_or(shared) as u32, i as u32));
            }
            if !w.cells.usable(c) {
                continue;
            }
            let (a, b) = shroud::point_candidates_on(ground_centre(w, c), quirk, on_flat_grid);
            for k in std::iter::once(a).chain(b) {
                if !POINT_CELL_RANGE.contains(&k.x) || !POINT_CELL_RANGE.contains(&k.y) {
                    volatile.push(i as u32);
                    continue;
                }
                // spec: S-0409 claim 14 (a cell that is not legal reads the shared state)
                let j = w.cells.idx(k).unwrap_or(shared);
                pairs.push((j as u32, i as u32));
            }
        }
        pairs.sort_unstable();
        pairs.dedup();
        volatile.dedup();
        let mut starts = vec![0u32; shared + 2];
        for &(j, _) in &pairs {
            if let Some(s) = starts.get_mut(j as usize + 1) {
                *s += 1;
            }
        }
        for j in 1..starts.len() {
            starts[j] += starts[j - 1];
        }
        Self {
            volatile,
            starts,
            of: pairs.into_iter().map(|(_, i)| i).collect(),
        }
    }

    /// Append the pixels affected by changed shroud marks (S-0409 claim 14)
    /// and keep a copy for next time. Compare equal spans in bulk.
    fn changed_marks(&self, marks: &mut Option<Vec<u8>>, now: Option<&[u8]>, again: &mut Vec<u32>) {
        if let (Some(old), Some(now)) = (marks.as_mut(), now) {
            const CHUNK: usize = 64; // nocite: our comparison's chunk of marks
            for (k, (a, b)) in old.chunks_mut(CHUNK).zip(now.chunks(CHUNK)).enumerate() {
                if a == b {
                    continue;
                }
                for (j, (x, y)) in a.iter().zip(b).enumerate() {
                    if x != y {
                        again.extend_from_slice(self.of(k * CHUNK + j));
                    }
                }
                a.copy_from_slice(b);
            }
        }
        again.extend_from_slice(&self.volatile);
    }

    fn of(&self, j: usize) -> &[u32] {
        match (self.starts.get(j), self.starts.get(j + 1)) {
            (Some(&a), Some(&b)) => &self.of[a as usize..b as usize],
            _ => &[],
        }
    }
}

/// The overlay list position whose sprite colours every high-bridge cell
/// (S-0410 claim 9's bridge row).
const BRIDGE_SPRITE_POSITION: u8 = 24; // spec: S-0410 claim 9 r30 (the overlay type at list position 24, counted from 0)

/// The source of the point colour of usable cell `c` (S-0410 claim 9): the
/// first matching row of the claim's precedence table, `tile` (the tile
/// row) when none matches. `overlay_sprites` holds the sprites of the
/// overlay types with a loaded sprite.
fn point_source(
    w: &World,
    c: CellXY,
    tile: PointSource,
    overlay_sprites: &OverlaySprites,
) -> PointSource {
    // spec: S-0410 claim 9 (row 1: a cell that holds a terrain object, the pale yellow)
    let terrain_object = w
        .cells
        .list(c, Layer::Ground)
        .iter()
        .any(|&x| w.obj(x).is_some_and(|o| o.kind == Kind::Terrain));
    if terrain_object {
        return PointSource::TerrainObject;
    }
    let Some(cell) = w.cells.cell(c) else {
        return tile;
    };
    let r = w.rules();
    // spec: S-0410 claim 9 r30 (row 2: a cell an intact high bridge marks, S-0211 claim 15, whichever high-bridge overlay marked it, whatever overlay it holds, however many mark it); S-0211 claim 15 (d) (a destroyed high bridge's cells are no longer marked)
    if w.cells.is_bridge(c) {
        // spec: S-0410 claim 9 r30 (image frame 0 of the sprite of the overlay type at list position 24, as stored with no channel exchange; no loaded sprite or no image frame 0: (0, 0, 0)), claim 17
        let frames = overlay_sprites.get(&BRIDGE_SPRITE_POSITION);
        // design: render (S-0410 claim 9: an overlay type list of fewer than 25 types gives (0, 0, 0))
        let listed = r.overlays.len() > usize::from(BRIDGE_SPRITE_POSITION);
        return PointSource::Bridge(match frames {
            Some(f) if listed => frame_radar_colour(f, 0),
            _ => [0, 0, 0],
        });
    }
    // spec: S-0410 claim 9 r30 (a cell no intact high bridge marks, a low-bridge cell among them, proceeds to the rows below)
    if cell.overlay == glasnost_map::NO_OVERLAY {
        return tile;
    }
    let resource = r
        .overlays
        .get(usize::from(cell.overlay))
        .is_some_and(|o| o.tiberium);
    // spec: S-0410 claim 9 and T1 (an overlay at list position 239 counts as absent, under quirks.overlay_list_position_rules)
    let counts = minimap::overlay_rule(
        u32::from(cell.overlay),
        resource,
        u32::from(cell.overlay_data),
        r.quirks.overlay_list_position_rules,
    );
    let Some((frame, swap)) = counts else {
        return tile;
    };
    if let Some(frames) = overlay_sprites.get(&cell.overlay) {
        // spec: S-0410 claim 9 and T1 (a resource or another overlay: its sprite's frame radar colour at the image frame and channel order of overlay_rule), claim 17
        let stored = usize::try_from(frame).map_or([0, 0, 0], |k| frame_radar_colour(frames, k));
        return PointSource::Overlay(if swap {
            minimap::swap_green_blue(stored)
        } else {
            stored
        });
    }
    if resource {
        // spec: S-0410 claim 9 (a resource whose type has no sprite: the grey-yellow)
        PointSource::ResourceWithoutSprite
    } else {
        // spec: S-0410 claim 9 (another overlay type without a loaded sprite gives (0, 0, 0))
        PointSource::Overlay([0, 0, 0])
    }
}

/// The frame radar colour of image frame `k` of a sprite (S-0410 claim 17):
/// bytes 12, 13 and 14 of its 24-byte entry as red, green and blue, as
/// stored; byte 15 has no effect. An image frame with no pixel data gives its
/// entry's colour; one the sprite does not have gives (0, 0, 0).
fn frame_radar_colour(frames: &[glasnost_fmt::shp::ShpFrame], k: usize) -> Rgb {
    // spec: S-0410 claim 17 (bytes 12, 13, 14: red, green, blue; byte 15 ignored; an image frame the file does not have: (0, 0, 0))
    frames.get(k).map_or([0, 0, 0], |f| {
        let [r, g, b, _] = f.color.to_le_bytes();
        [r, g, b]
    })
}

/// The kept layers of one house's radar picture (render perf batch RP11,
/// #137).
///
/// design: render (#137). Below the objects, a pixel's colour (S-0410
/// claim 6: halved terrain in a friendly gap field, black when shrouded,
/// else terrain) and its shroud test (which claim 7's draw-time test reads
/// too) depend on the house and its dummy mode, the rules (their quirks),
/// the renderer's `quirks.shroud_on_flat_grid` and the map's footprint
/// (usable area). Any change to those inputs composes every pixel again.
/// The remaining inputs are the level and slope of the pixel's cell (its
/// usability and its ground point, S-0106), the house's shroud marks at
/// the point test's candidate cells and the friendly gap cells.
/// The pixel's cell is checked every picture,
/// and the marks and gap cells are compared whole; a pixel is composed
/// again when its cell's ground changed, when a mark or gap cell its
/// candidates read changed, or always when a candidate lies outside
/// [`POINT_CELL_RANGE`] (where the point test may wrap). The objects are
/// placed on top afresh every picture.
struct Layers {
    house: HouseId,
    dummy: bool,
    rules: Arc<SimRules>,
    on_flat_grid: bool,
    footprint: Footprint,
    /// The shroud's shared index, the number of legal cells.
    shared: usize,
    /// The house's shroud marks at the last picture; none when it keeps no
    /// shroud state (S-0409: such a house has every cell explored).
    marks: Option<Vec<u8>>,
    /// The cells of the friendly gap fields at the last picture.
    gaps: BTreeSet<u32>,
    /// Each pixel's cell's level and slope; none for a cell that is not legal.
    ground: Vec<Option<(i8, u8)>>,
    readers: Readers,
    /// Each pixel's shroud test (S-0410 claim 6).
    shrouded: Vec<bool>,
    /// Each pixel's colour below the objects.
    base: Vec<RadarColour>,
}

impl Layers {
    /// Every layer of `view.house`'s picture, worked out afresh.
    fn new(r: &Radar, w: &World, view: &View) -> Self {
        let n = r.cells.len();
        let h = view.house;
        let mut l = Self {
            house: h,
            dummy: w.dummy_house(Some(h)),
            rules: w.rules_arc(),
            on_flat_grid: view.on_flat_grid,
            footprint: *w.cells.grid.footprint(),
            shared: w.cells.grid.len(),
            marks: house_marks(w, h).map(<[u8]>::to_vec),
            gaps: friendly_gap_cells(w, h).unwrap_or_default(),
            ground: r.cells.iter().map(|&c| ground_of(w, c)).collect(),
            readers: Readers::new(&r.cells, w, view.on_flat_grid, false),
            shrouded: vec![false; n],
            base: vec![[0, 0, 0]; n],
        };
        for i in 0..n {
            l.compose(r, w, i);
        }
        l
    }

    /// Whether the key of the layers is still the world's and the view's.
    fn fits(&self, r: &Radar, w: &World, view: &View) -> bool {
        self.house == view.house
            && self.dummy == w.dummy_house(Some(view.house))
            && std::ptr::eq(Arc::as_ptr(&self.rules), w.rules())
            && self.on_flat_grid == view.on_flat_grid
            && self.footprint == *w.cells.grid.footprint()
            && self.shared == w.cells.grid.len()
            && self.marks.as_ref().map(Vec::len) == house_marks(w, view.house).map(<[u8]>::len)
            && self.base.len() == r.cells.len()
    }

    /// Brings the layers up to the world: composes again the pixels whose
    /// inputs changed since the last picture.
    fn update(&mut self, r: &Radar, w: &World) {
        let mut again: Vec<u32> = Vec::new();
        let mut moved = false;
        for (i, &c) in r.cells.iter().enumerate() {
            let g = ground_of(w, c);
            if g != self.ground[i] {
                self.ground[i] = g;
                again.push(i as u32);
                moved = true;
            }
        }
        if moved {
            self.readers = Readers::new(&r.cells, w, self.on_flat_grid, false);
        }
        self.readers
            .changed_marks(&mut self.marks, house_marks(w, self.house), &mut again);
        if let Some(gaps) = friendly_gap_cells(w, self.house) {
            if gaps != self.gaps {
                for &j in gaps.symmetric_difference(&self.gaps) {
                    again.extend_from_slice(self.readers.of(j as usize));
                }
                self.gaps = gaps;
            }
        } else if !self.gaps.is_empty() {
            for &j in &self.gaps {
                again.extend_from_slice(self.readers.of(j as usize));
            }
            self.gaps.clear();
        }
        for i in again {
            self.compose(r, w, i as usize);
        }
    }

    /// Composes pixel `i` below the objects (S-0410 claim 6).
    fn compose(&mut self, r: &Radar, w: &World, i: usize) {
        let c = r.cells[i];
        let shrouded = minimap::cell_shrouded_on(w, self.house, c, self.on_flat_grid);
        self.shrouded[i] = shrouded;
        self.base[i] = if in_friendly_gap(w, c, &self.gaps, self.on_flat_grid) {
            // spec: S-0410 claim 6 (in a friendly gap field: the pixel's own terrain colour, halved)
            r.halved[i]
        } else if shrouded {
            // spec: S-0410 claim 6 (shrouded: black)
            [0, 0, 0]
        } else {
            r.plain[i]
        };
    }

    /// The picture: the kept colours with the objects on top (S-0410
    /// claims 6 and 8), written into `out`.
    fn picture_into(
        &self,
        r: &Radar,
        w: &World,
        view: &View,
        arrivals: &Arrivals,
        out: &mut Vec<RadarColour>,
    ) {
        let h = self.house;
        out.clear();
        out.extend_from_slice(&self.base);
        let (iw, ih) = (r.img.width.max(0), r.img.height.max(0));
        // spec: S-0410 claim 8 (only a pixel some object is listed at can have a winner, among the objects listed there)
        let mut listed: Vec<(usize, (i32, usize), ObjectId)> = arrivals
            .at
            .iter()
            .filter(|&(&(_, (p, q)), _)| (0..iw).contains(&p) && (0..ih).contains(&q))
            .map(|(&(id, (p, q)), &arr)| ((q * iw + p) as usize, arr, id))
            .collect();
        listed.sort_unstable();
        for at in listed.chunk_by(|a, b| a.0 == b.0) {
            let i = at[0].0;
            let own = |id: ObjectId| w.obj(id).is_some_and(|o| o.owner == Some(h));
            // spec: S-0410 claim 8 (own objects first, the latest arrival first; then the others, the earliest first; the first that passes the draw-time tests)
            let winner = at
                .iter()
                .rev()
                .filter(|x| own(x.2))
                .chain(at.iter().filter(|x| !own(x.2)))
                .map(|x| x.2)
                .find(|&id| shown(w, h, id, self.shrouded[i]));
            let Some(id) = winner else { continue };
            // spec: S-0410 claim 8 and S-0516 claim 38 (a disguised unit: its owner's colour when the owner allies H, otherwise its disguise house's, the neutral fallback when the disguise has no house)
            let c = glasnost_sim::cloak::view::radar_house(w, id, Some(h))
                .map_or(view.neutral, |ow| (view.house_colour)(ow));
            let mut rc = minimap::radar_colour(c, view.bits);
            let t_left = (view.flash)(id);
            // spec: S-0410 claim 10 (only objects of the shown house flash)
            if own(id) && t_left >= 1 && minimap::flash_inverted(t_left, view.flash_frame_time) {
                rc = minimap::inverted(rc, view.bits);
            }
            out[i] = rc;
        }
    }
}

/// Incremental base-layer cache for watch-perspective radar pictures
/// (`Vision::Player` and `Vision::Fog`): tracks shroud marks, ground height
/// changes, and optional fog sight bitmap so unchanged pixels are not
/// re-evaluated every tick.
struct WatchLayers {
    house: HouseId,
    rules: Arc<SimRules>,
    footprint: Footprint,
    shared: usize,
    dummy: bool,
    fog: bool,
    revisions: Option<WatchRevisions>,
    marks: Option<Vec<u8>>,
    /// One F3 mapping shared by terrain, fog and object visibility.
    cells: Arc<[CellXY]>,
    /// Deduplicated legal cells referenced by `cells`, paired with their
    /// grid index and last observed `(level, slope)`.
    unique_ground: Vec<GroundTrack>,
    readers: Readers,
    explored: Vec<bool>,
    shrouded: Vec<bool>,
    clear: Vec<bool>,
    base: Vec<RadarColour>,
}

impl WatchLayers {
    fn new(
        r: &Radar,
        w: &World,
        sight: &super::watch::Sight,
        revisions: Option<WatchRevisions>,
    ) -> Self {
        let n = r.plain.len();
        let h = sight.house;
        let cells = r.cells_for(w);
        let mut unique: Vec<(usize, CellXY)> = cells
            .iter()
            .filter_map(|&c| w.cells.idx(c).map(|idx| (idx, c)))
            .collect();
        unique.sort_unstable_by_key(|&(idx, _)| idx);
        unique.dedup_by_key(|x| x.0);
        let unique_ground = unique
            .into_iter()
            .map(|(idx, cell)| GroundTrack {
                cell,
                idx,
                ground: ground_of(w, cell),
            })
            .collect();
        let mut l = Self {
            house: h,
            rules: w.rules_arc(),
            footprint: *w.cells.grid.footprint(),
            shared: w.cells.grid.len(),
            dummy: w.dummy_house(Some(h)),
            fog: sight.fog(),
            revisions,
            marks: house_marks(w, h).map(<[u8]>::to_vec),
            unique_ground,
            readers: Readers::new(&cells, w, true, true),
            cells,
            explored: vec![false; n],
            shrouded: vec![false; n],
            clear: vec![false; n],
            base: vec![[0, 0, 0]; n],
        };
        for i in 0..n {
            l.compose_pixel(r, w, sight, i);
        }
        l
    }

    fn fits(&self, r: &Radar, w: &World, sight: &super::watch::Sight) -> bool {
        self.house == sight.house
            && std::ptr::eq(Arc::as_ptr(&self.rules), w.rules())
            && self.footprint == *w.cells.grid.footprint()
            && self.shared == w.cells.grid.len()
            && self.dummy == w.dummy_house(Some(sight.house))
            && self.marks.as_ref().map(Vec::len) == house_marks(w, sight.house).map(<[u8]>::len)
            && self.base.len() == r.plain.len()
    }

    fn update(
        &mut self,
        r: &Radar,
        w: &World,
        sight: &super::watch::Sight,
        revisions: Option<WatchRevisions>,
    ) {
        if revisions.is_some() && self.revisions == revisions {
            return;
        }
        let mut again: Vec<u32> = Vec::new();
        let mut moved = false;
        for track in &mut self.unique_ground {
            let g = ground_of(w, track.cell);
            if g != track.ground {
                track.ground = g;
                again.extend_from_slice(self.readers.of(track.idx));
                moved = true;
            }
        }
        if moved {
            self.readers = Readers::new(&self.cells, w, true, true);
        }
        self.readers
            .changed_marks(&mut self.marks, house_marks(w, self.house), &mut again);
        for i in again {
            self.compose_pixel(r, w, sight, i as usize);
        }

        let new_fog = sight.fog();
        let fog_changed = new_fog != self.fog;
        let sight_may_differ = new_fog
            && (revisions.is_none() || self.revisions.map(|r| r.1) != revisions.map(|r| r.1));
        self.fog = new_fog;
        self.revisions = revisions;

        if fog_changed || sight_may_differ {
            for i in 0..self.base.len() {
                if !self.explored[i] {
                    self.clear[i] = false;
                    self.base[i] = [0, 0, 0];
                    continue;
                }
                let cl = if new_fog {
                    self.cells.get(i).is_some_and(|&c| sight.clear(w, c))
                } else {
                    true
                };
                self.clear[i] = cl;
                self.base[i] = if cl { r.plain[i] } else { r.halved[i] };
            }
        }
    }

    fn compose_pixel(&mut self, r: &Radar, w: &World, sight: &super::watch::Sight, i: usize) {
        let Some(&c) = self.cells.get(i) else {
            self.explored[i] = false;
            self.shrouded[i] = true;
            self.clear[i] = false;
            self.base[i] = [0, 0, 0];
            return;
        };
        let exp = sight.explored(w, c);
        let shr = minimap::cell_shrouded_on(w, self.house, c, true);
        let cl = exp && sight.clear(w, c);
        self.explored[i] = exp;
        self.shrouded[i] = shr;
        self.clear[i] = cl;
        self.base[i] = if !exp {
            [0, 0, 0]
        } else if cl {
            r.plain[i]
        } else {
            r.halved[i]
        };
    }
}

/// The draw-time tests of S-0410 claim 7 for a listed object at a pixel
/// whose cell's shroud test is `shrouded`.
fn shown(w: &World, h: HouseId, id: ObjectId, shrouded: bool) -> bool {
    let Some(o) = w.obj(id) else { return false };
    // spec: S-0410 claim 7 (not owned by H: the cell shown at its pixel is not shrouded)
    if o.owner != Some(h) && shrouded {
        return false;
    }
    let (econ, insignificant) = type_fields(w, o);
    // spec: S-0410 Import mapping (RadarInvisible absent: no) and claim 7 (radar-invisible, unless H allies its owner, H's side)
    if econ.and_then(|e| e.radar_invisible).unwrap_or(false) && !w.allied(Some(h), o.owner) {
        return false;
    }
    !hidden_insignificant(w, o, econ, insignificant)
}

/// The house's shroud marks, none when it keeps no shroud state (S-0409
/// claim 1).
fn house_marks(w: &World, h: HouseId) -> Option<&[u8]> {
    w.econ
        .shroud
        .houses
        .get(usize::from(h.0))?
        .as_ref()
        .map(|s| s.marks.as_slice())
}

/// A cell's level and slope, which its usability and its ground point read.
fn ground_of(w: &World, c: CellXY) -> Option<(i8, u8)> {
    w.cells.cell(c).map(|x| (x.level, x.slope))
}

/// The point the radar's shroud and gap tests take for a cell (S-0410
/// claim 6).
fn ground_centre(w: &World, c: CellXY) -> Pos {
    let p = Pos::centre(c, 0);
    // spec: S-0410 claim 6 (the cell surface height at its centre, S-0106 claims 2 and 3; a slope's centre may lie above its level)
    let z = w.surface_at(p.x, p.y);
    Pos::new(p.x, p.y, z)
}

/// The cells covered by gap fields friendly to the house (S-0410 Terms):
/// its own or an ally's (its side), or any field once it is defeated.
/// No generator means no set to construct and no need to test defeat.
fn friendly_gap_cells(w: &World, h: HouseId) -> Option<BTreeSet<u32>> {
    let mut fields = w.objects.values().filter_map(|o| o.econ.sight.gap.as_ref());
    let first = fields.next()?;
    let defeated = victory::defeated(w, h);
    let mut out = BTreeSet::new();
    for g in std::iter::once(first).chain(fields) {
        // spec: S-0410 Terms (a friendly gap field: the house's own or an ally's, any once the house is defeated)
        if defeated || w.allied(Some(h), g.owner) {
            out.extend(g.cells.iter().copied());
        }
    }
    Some(out)
}

/// Whether a cell lies in a friendly gap field (S-0410 claim 6).
fn in_friendly_gap(w: &World, c: CellXY, cells: &BTreeSet<u32>, on_flat_grid: bool) -> bool {
    // spec: S-0410 claim 6 (in a friendly gap field only when its candidate cells are covered by one: with no covered cell, none is)
    if cells.is_empty() || !w.cells.usable(c) {
        return false;
    }
    // spec: S-0410 claim 6, S-0110 claim 8 (the same candidate cells as the shroud test, heights below 0 included, quirks.shroud_negative_odd_pair; quirks.shroud_on_flat_grid off takes precedence)
    let (a, b) = shroud::point_candidates_on(
        ground_centre(w, c),
        w.rules().quirks.shroud_negative_odd_pair,
        on_flat_grid,
    );
    let inside = |c: CellXY| w.cells.idx(c).is_some_and(|i| cells.contains(&(i as u32)));
    // spec: S-0410 claim 6 (for odd z the gap test needs both candidate cells in a friendly gap field)
    inside(a) && b.is_none_or(inside)
}

#[cfg(test)]
mod watch_unit_tests {
    use super::*;
    use crate::mapview::watch::Sight;
    use glasnost_sim::cloak::{
        CloakState,
        disguise::{Disguise, DisguiseAs},
    };
    use glasnost_sim::testkit;

    // spec: S-0410 F2 and Terms. Keep an independent scalar conversion
    // for the centred image, including its opaque black margins.
    fn reference_blit(img: &Image, pixels: &[RadarColour]) -> Vec<u8> {
        let mut out = [0, 0, 0, 255].repeat((SIZE.0 * SIZE.1) as usize);
        for q in 0..img.height {
            for p in 0..img.width {
                let Some(c) = pixels.get((q * img.width + p) as usize) else {
                    continue;
                };
                let at = (((img.top + q) * SIZE.0 + img.left + p) * 4) as usize;
                for ch in 0..3 {
                    out[at + ch] = (c[ch] << (8 - DISPLAY_BITS.0[ch])) as u8;
                }
            }
        }
        out
    }

    #[test]
    fn radar_blit_preserves_the_centred_image_and_black_margins() {
        let w = testkit::game_with(&test_rules(false), 40, 2);
        let mut r = coloured_radar(&w);
        let (mw, mh) = SIZE;
        let pixels: Vec<_> = (0..mw * mh)
            .map(|i| minimap::radar_colour([i as u8, (i / 9) as u8, 173], DISPLAY_BITS))
            .collect();
        let mut out = Vec::new();
        // spec: S-0410 F2. The shorter side can truncate to zero, or
        // leave unequal margins when the difference is odd.
        for (width, height) in [
            (0, mh),
            (1, mh),
            (55, mh),
            (mw, mh),
            (mw, 71),
            (mw, 1),
            (mw, 0),
        ] {
            r.img.width = width;
            r.img.height = height;
            r.img.left = (mw - width) / 2;
            r.img.top = (mh - height) / 2;
            let n = (width * height) as usize;
            for len in [n, n.saturating_sub(1), n / 3, 0, pixels.len()] {
                Radar::reset_rgba(&mut out);
                r.blit(&pixels[..len], &mut out);
                assert!(
                    out == reference_blit(&r.img, &pixels[..len]),
                    "{width} × {height}, {len} pixels"
                );
            }
        }
    }

    // spec: S-0410 claims 5, 7 and 8, F2 to F4. The shorter side can
    // truncate to zero even with a discovered vehicle on a usable cell.
    #[test]
    fn empty_radar_image_has_no_arrivals_pixels_or_hits() {
        use glasnost_map::{Cell, CellGrid};

        let house = HouseId(0);
        let black = [0, 0, 0, 255].repeat((SIZE.0 * SIZE.1) as usize);
        for (fp, size) in [
            (Footprint::new(40, 150, [20, 0, 1, 150]), (0, SIZE.1)),
            (Footprint::new(320, 40, [0, 20, 320, 1]), (SIZE.0, 0)),
        ] {
            let mut map = testkit::empty_map(40);
            map.footprint = fp;
            map.cells = CellGrid::new(fp);
            for c in fp.visiting_order(false) {
                *map.cells.get_mut(c).unwrap() = Cell {
                    tile: 0,
                    stream: true,
                    ..Cell::BLANK
                };
            }
            let mut w = glasnost_sim::load::new_game(
                testkit::rules(),
                &map,
                testkit::catalogue(),
                &testkit::setup(2),
            )
            .unwrap();
            let c = w
                .cells
                .grid
                .iter()
                .map(|(c, _)| c)
                .filter(|&c| w.cells.usable(c))
                .nth(12)
                .unwrap();
            shroud::area_reveal(&mut w, house, Pos::centre(c, 0), 3);
            let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, c, 0);
            w.houses[0].econ.radar.available = true;
            assert!(w.obj(id).unwrap().on_map && shroud::discovered(&w, house, id));

            let mut r = coloured_radar(&w);
            assert_eq!((r.img.width, r.img.height), size);
            let mut replay = Arrivals::default();
            replay.at.insert((id, (0, 0)), (0, 0));
            r.adopt_arrivals(replay.clone());
            r.observe(&w, Some(house));
            assert!(r.arrivals().at.is_empty());
            r.observe_into(&mut replay, &w, house);
            assert!(replay.at.is_empty());

            let mut out = black.clone();
            let mut check = |draw: &dyn Fn(&mut Vec<u8>)| {
                out.fill(127);
                r.scratch_pixels.borrow_mut().push([1; 3]);
                draw(&mut out);
                assert!(out == black, "{fp:?}");
                assert!(r.scratch_pixels.borrow().is_empty());
            };
            check(&|out| r.rgba_into(&w, Some(house), out));
            check(&|out| r.rgba_into(&w, None, out));
            for fog in [false, true] {
                let sight = Sight::new(&w, house, fog);
                assert!(sight.radar(&w, w.obj(id).unwrap()));
                check(&|out| r.watch_rgba_into(&w, &sight, Some((1, 1)), out));
            }
            assert!(r.watch_pixels(&w).is_empty());
            assert!(r.marker_pixel(w.obj(id).unwrap().pos).is_none());
            assert!((0..SIZE.1).all(|y| (0..SIZE.0).all(|x| r.cell_at(&w, x, y).is_none())));
        }
    }

    /// Direct uncached reference implementation of watch radar composition
    /// using `minimap::listed` + `minimap::shown` + per-pixel `s.explored`/`s.clear`.
    fn reference_watch_rgba(r: &Radar, w: &World, sight: Option<&Sight>) -> Vec<u8> {
        let cells = minimap::pixel_cells(&r.grid, &r.img, w.rules().quirks.radar_pixel_cell_shift);
        let size = (r.img.width.max(0) * r.img.height.max(0)) as usize;
        let mut buf: Vec<RadarColour> = (0..size)
            .map(|i| {
                let plain = r
                    .terrain
                    .get(i)
                    .copied()
                    .map_or([0, 0, 0], |t| minimap::radar_colour(t, DISPLAY_BITS));
                let Some(s) = sight else { return plain };
                let Some(&c) = cells.get(i) else {
                    return [0, 0, 0];
                };
                if !s.explored(w, c) {
                    [0, 0, 0]
                } else if s.clear(w, c) {
                    plain
                } else {
                    minimap::halved(plain)
                }
            })
            .collect();
        for o in w.objects.non_terrain_values() {
            if !watch_listed(w, o) {
                continue;
            }
            let pixels = if let Some(s) = sight {
                if !s.radar(w, o) {
                    continue;
                }
                minimap::listed(w, s.house, o.id, &r.grid, &r.img)
            } else if o.kind == Kind::Building {
                let top = minimap::object_pixel(&r.grid, &r.img, o.pos.x, o.pos.y, false);
                minimap::building_pixels(&r.img, top, o.foundation)
            } else {
                vec![minimap::object_pixel(
                    &r.grid, &r.img, o.pos.x, o.pos.y, false,
                )]
            };
            let owner = sight.map_or(o.owner, |s| {
                glasnost_sim::cloak::view::radar_house(w, o.id, Some(s.house))
            });
            let c = owner.map_or(r.neutral, |h| {
                r.colours
                    .get(usize::from(h.0))
                    .copied()
                    .unwrap_or(NO_HOUSE_COLOUR)
            });
            let rc = minimap::radar_colour(c, DISPLAY_BITS);
            for (p, q) in pixels {
                if !(0..r.img.width).contains(&p) || !(0..r.img.height).contains(&q) {
                    continue;
                }
                let i = (q * r.img.width + p) as usize;
                if let Some(s) = sight {
                    if !minimap::shown(w, s.house, o.id, (p, q), &r.grid, &r.img) {
                        continue;
                    }
                    if o.owner != Some(s.house) && cells.get(i).is_none_or(|&c| !s.clear(w, c)) {
                        continue;
                    }
                }
                buf[i] = rc;
            }
        }
        reference_blit(&r.img, &buf)
    }

    fn test_rules(shift: bool) -> glasnost_rules::schema::Ruleset {
        let mut rules = testkit::ruleset();
        rules
            .registries
            .entry("buildings".into())
            .or_default()
            .push("YARD".into());
        let mut yard = glasnost_rules::sim::BuildingType {
            strength: Some(500),
            foundation: Some([2, 2]),
            ..Default::default()
        };
        yard.econ.sight = Some(6);
        rules.sim.buildings.insert("YARD".into(), yard);
        rules.globals.quirks.radar_pixel_cell_shift = shift;
        rules
    }

    // spec: S-0410 claims 6, 7 and 8, F3, F4 and F8 (pixel-cell mapping under quirks.radar_pixel_cell_shift on and off, shroud and terrain base colours, radar object visibility, building F8 pixel sets and mobile F4 pixels), S-0516 claims 27 and 38 (a cloaked enemy without sensor coverage is hidden on radar; a disguised enemy takes its disguise house's radar colour)
    // design: watch mode (overview, player vision and live-fog perspectives with cached WatchLayers base, object-pixel and foundation caches, and watch_rgba_into buffer reuse match the direct uncached reference)
    #[test]
    fn watch_rgba_matches_reference_across_visions_entities_and_shift() {
        for shift in [true, false] {
            let rules = test_rules(shift);
            let mut w = testkit::game_with(&rules, 40, 2);
            let c0 = testkit::mid(40, 0, 0);
            let c1 = testkit::mid(40, 4, 2);
            let c2 = testkit::mid(40, -3, 3);
            let c3 = testkit::mid(40, 2, -4);
            let c4 = testkit::mid(40, -6, -5);
            shroud::area_reveal(&mut w, HouseId(0), Pos::centre(c0, 0), 10);

            let b_own = testkit::spawn(&mut w, Kind::Building, "YARD", 0, c0, 0);
            let b_enemy = testkit::spawn(&mut w, Kind::Building, "YARD", 1, c1, 0);
            let v_own = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, c2, 0);
            let v_cloaked = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, c3, 0);
            let v_disguised = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, c4, 0);
            w.obj_mut(b_own).unwrap().foundation = (3, 3);
            w.obj_mut(b_enemy).unwrap().foundation = (2, 2);
            // spec: S-0516 claim 27 (cloaked enemy hidden on radar without sensor coverage)
            w.obj_mut(v_cloaked).unwrap().cloak.state = CloakState::Cloaked;
            // spec: S-0516 claim 38 (disguised enemy drawn in its disguise house's radar colour)
            w.obj_mut(v_disguised).unwrap().cloak.disguise = Some(Disguise {
                what: Some(DisguiseAs::Vehicle(0)),
                house: Some(HouseId(0)),
                since: 0,
            });
            testkit::run(&mut w, 1);
            // Give active sight around c0 & c1 so Fog differs from Player.
            let mut seen_cells = Vec::new();
            for dy in -5..=5 {
                for dx in -5..=5 {
                    let cell = CellXY::new(c0.x + dx, c0.y + dy);
                    if let Some(i) = w.cells.idx(cell) {
                        seen_cells.push(i as u32);
                    }
                }
            }
            w.obj_mut(b_own).unwrap().econ.sight.sight = Some(shroud::Applied {
                owner: Some(HouseId(0)),
                houses: vec![HouseId(0)],
                cells: seen_cells,
            });
            let _ = v_own;

            let colours = vec![[220, 40, 40], [40, 120, 240]];
            let tiles = BTreeMap::new();
            let r = Radar::new(&w, Theater::Temperate, &tiles, colours, [180, 180, 180])
                .expect("radar builds");

            // design: watch mode (overview with no sight shows unshrouded terrain and every watch-listed object)
            assert_eq!(r.rgba(&w, None), reference_watch_rgba(&r, &w, None));

            // design: watch mode (player vision and live-fog perspectives, repeated calls with object move and sight change)
            let s_player = Sight::new(&w, HouseId(0), false);
            assert_eq!(
                r.watch_rgba(&w, &s_player),
                reference_watch_rgba(&r, &w, Some(&s_player))
            );
            // Move an enemy vehicle and ensure pixel cache follows.
            w.obj_mut(v_disguised).unwrap().pos = Pos::centre(c1, 0);
            assert_eq!(
                r.watch_rgba(&w, &s_player),
                reference_watch_rgba(&r, &w, Some(&s_player))
            );

            let s_fog = Sight::new(&w, HouseId(0), true);
            let mut buf = Vec::new();
            r.watch_rgba_into(&w, &s_fog, Some((1, 1)), &mut buf);
            assert_eq!(buf, reference_watch_rgba(&r, &w, Some(&s_fog)));
            let cap = buf.capacity();
            // Second call reuses allocation with zero reallocations.
            r.watch_rgba_into(&w, &s_fog, Some((1, 1)), &mut buf);
            assert_eq!(buf.capacity(), cap);
            assert_eq!(buf, reference_watch_rgba(&r, &w, Some(&s_fog)));
        }
    }

    fn coloured_radar(w: &World) -> Radar {
        let tiles = w
            .cells
            .grid
            .iter()
            .map(|(c, _)| (c, [128, 160, 192]))
            .collect();
        Radar::new(
            w,
            Theater::Temperate,
            &tiles,
            vec![[224, 40, 40], [40, 120, 240]],
            [160; 3],
        )
        .unwrap()
    }

    // spec: S-0410 claim 6, S-0110 claim 8. Design #439 makes every cell
    // explored for a dummy house without changing its stored shroud marks.
    #[test]
    fn player_radar_tracks_dummy_mode_in_both_directions_without_a_tick() {
        let house = HouseId(0);
        for shift in [false, true] {
            let mut w = testkit::game_with(&test_rules(shift), 40, 2);
            w.houses[0].econ.radar.available = true;
            let r = coloured_radar(&w);
            let (x, y) = (SIZE.0 / 2, SIZE.1 / 2);
            let cell = r.cell_at(&w, x, y).unwrap();
            assert!(w.cells.usable(cell));
            assert!(!shroud::explored(&w, house, cell));
            let at = ((y * SIZE.0 + x) * 4) as usize;
            for dummy in [false, true, false] {
                w.houses[0].econ.setup.dummy = dummy;
                let picture = r.rgba(&w, Some(house));
                // spec: S-0410 claim 9, F7 (tile channels halved).
                let expected = if dummy { [64, 80, 96] } else { [0; 3] };
                assert_eq!(
                    &picture[at..at + 3],
                    &expected,
                    "shift {shift}, dummy {dummy}"
                );
                assert_eq!(picture, r.rgba_composed(&w, Some(house)));
            }
        }
    }

    // spec: S-0410 claims 6, 7 and 8, F3 and F4 (the world decides which
    // cell the pixel tests). Design: watch fog also reads that cell.
    #[test]
    fn a_changed_shift_remaps_exploration_fog_and_enemy_pixels_together() {
        let house = HouseId(0);
        for shift in [false, true] {
            let original = testkit::game_with(&test_rules(!shift), 40, 2);
            let mut w = testkit::game_with(&test_rules(shift), 40, 2);
            let mut reused = coloured_radar(&original);
            let mut fresh = coloured_radar(&w);

            // Either side of this cell boundary projects to the same F4
            // pixel. Put the cart on the side the current F3 rule reads.
            let cell = testkit::mid(40, i32::from(shift), 3);
            let mut pos = Pos::centre(cell, 0);
            pos.x += if shift { -64 } else { 64 };
            pos.y -= 64;
            let (x, y) = fresh.marker_pixel(pos).unwrap();
            assert_eq!(fresh.cell_at(&w, x, y), Some(cell));
            assert_ne!(reused.cell_at(&original, x, y), Some(cell));
            let at = ((y * SIZE.0 + x) * 4) as usize;
            let check = |w: &World, fog: bool, expected: Rgb| {
                let sight = Sight::new(w, house, fog);
                let picture = reused.watch_rgba(w, &sight);
                assert_eq!(&picture[at..at + 3], &expected, "shift {shift}, fog {fog}");
                assert_eq!(picture, fresh.watch_rgba(w, &sight));
            };
            // Warm both mappings before changing a single shroud mark.
            let original_sight = Sight::new(&original, house, false);
            let before = reused.watch_rgba(&original, &original_sight);
            check(&w, false, [0; 3]);
            shroud::area_reveal(&mut w, house, pos, 2);
            let idx = w.cells.idx(cell).unwrap();
            let marks = &mut w.econ.shroud.houses[0].as_mut().unwrap().marks;
            let explored = marks[idx];
            marks.fill(0);
            marks[idx] = explored;
            // spec: S-0410 claim 9, F7 (tile channels halved). Watch fog
            // halves the displayed terrain once more.
            check(&w, false, [64, 80, 96]);
            check(&w, true, [32, 40, 48]);

            // The one explored cell acquires live sight of the enemy.
            let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 1, cell, 0);
            let cart = w.obj_mut(id).unwrap();
            cart.pos = pos;
            cart.econ.sight.sight = Some(shroud::Applied {
                owner: Some(HouseId(1)),
                houses: vec![house],
                cells: vec![idx as u32],
            });
            check(&w, true, [40, 120, 240]);
            assert_eq!(before, reused.watch_rgba(&original, &original_sight));

            // Ordinary play's uncached fallback also uses the current F3.
            w.houses[0].econ.radar.available = true;
            let terrain = reused.rgba(&w, Some(house));
            assert_eq!(&terrain[at..at + 3], &[64, 80, 96]);
            assert_eq!(terrain, fresh.rgba(&w, Some(house)));
            reused.observe(&w, Some(house));
            fresh.observe(&w, Some(house));
            let enemy = reused.rgba(&w, Some(house));
            assert_eq!(&enemy[at..at + 3], &[40, 120, 240]);
            assert_eq!(enemy, fresh.rgba(&w, Some(house)));
        }
    }

    // spec: S-0410 claims 7, 8, 10 and 16. Design: changes to arrivals,
    // flashes and colours can all require an upload between ticks.
    #[test]
    fn picture_revisions_distinguish_replacement_and_direct_edits_but_not_draws() {
        let mut w = testkit::game_with(&test_rules(true), 40, 2);
        let house = HouseId(0);
        let id = testkit::spawn(&mut w, Kind::Vehicle, "CART", 0, testkit::mid(40, 0, 0), 0);
        w.houses[0].econ.radar.available = true;
        w.econ.shroud.houses[0]
            .as_mut()
            .unwrap()
            .discovered
            .insert(id);
        let mut revisions = BTreeSet::new();
        let mut draw = |r: &Radar| {
            let revision = r.picture_revision();
            assert!(revisions.insert(revision));
            let picture = r.rgba(&w, Some(house));
            assert_eq!(revision, r.picture_revision());
            assert_eq!(picture, r.rgba_composed(&w, Some(house)));
            picture
        };
        let mut r = coloured_radar(&w);
        let terrain = draw(&r);
        r.observe(&w, Some(house));
        let normal = draw(&r);
        assert_ne!(normal, terrain);
        r.start_flashes(&[id], &w);
        assert_eq!(draw(&r), normal);
        r.set_flash_times(FlashTimes {
            frame: 1,
            combat: 2,
        });
        assert_ne!(draw(&r), normal);
        r.end_flashes();
        assert_eq!(draw(&r), normal);
        r.count_flashes(&[], &w);
        assert_eq!(draw(&r), normal);
        r.set_house_colours(vec![[32, 224, 48]]);
        assert_ne!(draw(&r), normal);
        r.adopt_arrivals(Arrivals::default());
        assert_eq!(draw(&r), terrain);
        assert_eq!(draw(&coloured_radar(&w)), terrain);
    }

    // spec: S-0410 claims 1, 2, 6, 7 and 8 (an active powered radar building makes radar available in the house update; a friendly gap field halves its covered terrain pixels' channel values and removing the field restores the unhalved terrain, under quirks.radar_pixel_cell_shift on and off; render perf batch RP11, #137: Layers' no-gap fast path matches minimap::compose_kept across addition and removal)
    #[test]
    fn friendly_gap_fast_path_tracks_gap_addition_and_removal() {
        for shift in [true, false] {
            let mut rules = test_rules(shift);
            // spec: S-0410 claim 1 (a powered radar building qualifies for radar)
            let yard = rules.sim.buildings.get_mut("YARD").expect("YARD type");
            yard.econ.radar = Some(true);
            yard.econ.power = Some(100);
            let mut w = testkit::game_with(&rules, 40, 2);
            let c0 = testkit::mid(40, 0, 0);
            shroud::area_reveal(&mut w, HouseId(0), Pos::centre(c0, 0), 12);
            let b = testkit::spawn(&mut w, Kind::Building, "YARD", 0, c0, 0);
            // spec: S-0410 claim 2 (a building entry schedules a radar recheck in the next house update)
            testkit::run(&mut w, 1);
            assert!(
                radar::available(&w, HouseId(0)),
                "house 0 radar must be available, shift {shift}"
            );

            // Non-black tile colours so unhalved terrain pixels are clearly non-black and
            // strictly change when halved under S-0410 claim 6.
            let tiles: BTreeMap<CellXY, Rgb> = w
                .cells
                .grid
                .iter()
                .map(|(c, _)| {
                    let (x, y) = (c.x.rem_euclid(256), c.y.rem_euclid(256));
                    let colour = [
                        (80 + (x * 37) % 160) as u8,
                        (80 + (y * 53) % 160) as u8,
                        (80 + ((x + y) * 11) % 160) as u8,
                    ];
                    (c, colour)
                })
                .collect();
            let house0_colour: Rgb = [220, 40, 40];
            let house0_rc = minimap::radar_colour(house0_colour, DISPLAY_BITS);
            let house0_px: [u8; 4] = [
                (house0_rc[0] << (8 - DISPLAY_BITS.0[0])) as u8,
                (house0_rc[1] << (8 - DISPLAY_BITS.0[1])) as u8,
                (house0_rc[2] << (8 - DISPLAY_BITS.0[2])) as u8,
                255,
            ];
            let mut r = Radar::new(
                &w,
                Theater::Temperate,
                &tiles,
                vec![house0_colour, [40, 120, 240]],
                [180, 180, 180],
            )
            .expect("radar builds");
            r.observe(&w, Some(HouseId(0)));

            // spec: S-0410 claim 6 (no gap field -> unhalved terrain; Layers' no-gap fast path matches reference)
            let before = r.rgba(&w, Some(HouseId(0)));
            assert_eq!(
                before,
                r.rgba_composed(&w, Some(HouseId(0))),
                "no gap field, shift {shift}"
            );
            assert!(
                before
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .any(|&px| px != [0, 0, 0, 255] && px != house0_px),
                "radar image must contain non-black terrain pixels, shift {shift}"
            );
            // Steady-state update with no gaps still matches.
            assert_eq!(
                r.rgba(&w, Some(HouseId(0))),
                before,
                "repeated no-gap update, shift {shift}"
            );

            // spec: S-0410 claim 6 (adding a friendly gap field halves covered terrain pixels)
            let mut cells = Vec::new();
            for dy in -3..=3 {
                for dx in -3..=3 {
                    if let Some(i) = w.cells.idx(CellXY::new(c0.x + dx, c0.y + dy)) {
                        cells.push(i as u32);
                    }
                }
            }
            w.obj_mut(b).unwrap().econ.sight.gap = Some(shroud::Gap {
                owner: Some(HouseId(0)),
                houses: vec![HouseId(1)],
                cells,
                explored_at_start: Vec::new(),
            });
            let with_gap = r.rgba(&w, Some(HouseId(0)));
            assert_eq!(
                with_gap,
                r.rgba_composed(&w, Some(HouseId(0))),
                "with friendly gap field, shift {shift}"
            );
            assert_ne!(
                with_gap, before,
                "friendly gap field must halve covered terrain pixels, shift {shift}"
            );

            // spec: S-0410 claim 6 (removing the gap field invalidates halved pixels and restores plain terrain)
            w.obj_mut(b).unwrap().econ.sight.gap = None;
            let after = r.rgba(&w, Some(HouseId(0)));
            assert_eq!(
                after,
                r.rgba_composed(&w, Some(HouseId(0))),
                "after removing gap field, shift {shift}"
            );
            assert_eq!(
                after, before,
                "removing gap field must restore the exact unhalved image, shift {shift}"
            );
        }
    }
}
