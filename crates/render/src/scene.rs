//! A map scene: every image of the battlefield placed in world pixels, in
//! draw order, ready to be composited for any view position.
//!
//! The scene is built once per map (by the app's map viewer). Each frame,
//! [`Scene::compose`] turns it into [`compose::Drawing`]s for the current
//! view origin and depth reference and composites them on the CPU; the GPU
//! path (`map_gpu`) draws the same items with the same depth rules.
//!
//! World pixels and rows are those of S-0101 F1; a drawing's depth is tied to
//! world rows through the depth reference *C* (S-0102 F1), so items are
//! stored with world rows and converted to view rows per frame.

use std::ops::Range;

use glasnost_fmt::image::{IndexedImage, Rgb8};

use crate::compose::{
    self, ComposeQuirks, DepthSource, DepthTest, Drawing, Frame, Paint, Profile, Row565,
    SignedImage, expand565, row565,
};
use crate::spots::{self, SpotGroup};

/// What an item shows, for layer toggles and object info.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Group {
    /// Terrain tiles.
    Tiles,
    /// Overlays.
    Overlays,
    /// Smudges.
    Smudges,
    /// Terrain objects (trees and similar).
    TerrainObjects,
    /// Building bodies.
    Buildings,
    /// Building bibs.
    Bibs,
    /// Vehicles.
    Vehicles,
    /// Infantry.
    Infantry,
    /// Aircraft.
    Aircraft,
    /// Shadows of any kind.
    Shadows,
    /// Combat effects: projectiles, shots, detonations and animations
    /// (the app's placeholders).
    Effects,
    /// Status extras: health bars, selection brackets, insignia (S-0111).
    Status,
}

impl Group {
    /// Every group, in a fixed order.
    pub const ALL: [Group; 12] = [
        Group::Tiles,
        Group::Overlays,
        Group::Smudges,
        Group::TerrainObjects,
        Group::Buildings,
        Group::Bibs,
        Group::Vehicles,
        Group::Infantry,
        Group::Aircraft,
        Group::Shadows,
        Group::Effects,
        Group::Status,
    ];

    /// A short label.
    pub fn label(self) -> &'static str {
        match self {
            Group::Tiles => "tiles",
            Group::Overlays => "overlays",
            Group::Smudges => "smudges",
            Group::TerrainObjects => "terrain objects",
            Group::Buildings => "buildings",
            Group::Bibs => "bibs",
            Group::Vehicles => "vehicles",
            Group::Infantry => "infantry",
            Group::Aircraft => "aircraft",
            Group::Shadows => "shadows",
            Group::Effects => "combat effects",
            Group::Status => "status extras",
        }
    }

    /// Single-bit mask identifying this group (for O(1) [`Filter`] checks).
    #[inline]
    pub const fn bit(self) -> u16 {
        match self {
            Group::Tiles => 1 << 0,
            Group::Overlays => 1 << 1,
            Group::Smudges => 1 << 2,
            Group::TerrainObjects => 1 << 3,
            Group::Buildings => 1 << 4,
            Group::Bibs => 1 << 5,
            Group::Vehicles => 1 << 6,
            Group::Infantry => 1 << 7,
            Group::Aircraft => 1 << 8,
            Group::Shadows => 1 << 9,
            Group::Effects => 1 << 10,
            Group::Status => 1 << 11,
        }
    }
}

/// An item's depth, in world rows.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemDepth {
    /// A terrain tile (S-0102 F3): tile depth image index and the world row
    /// of the tile's ground reference top row.
    Tile {
        /// Index into [`Scene::images`] of the tile depth data.
        depth: Option<u32>,
        /// World row *t*.
        reference_row: i32,
    },
    /// A profile drawing (S-0102 F2).
    Profile {
        /// Profile.
        profile: Profile,
        /// Depth bias.
        bias: i32,
        /// Companion depth image: index into [`Scene::signed`] and its
        /// top-left world pixel.
        companion: Option<(u32, i32, i32)>,
    },
}

/// One placed image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Item {
    /// Index into [`Scene::images`].
    pub image: u32,
    /// World pixel of the image's top-left corner.
    pub x: i32,
    /// World pixel of the image's top-left corner.
    pub y: i32,
    /// Depth test.
    pub test: DepthTest,
    /// Depth.
    pub depth: ItemDepth,
    /// Paint: a row of [`Scene::rows`] or a shadow.
    pub paint: Paint,
    /// Group, for toggles.
    pub group: Group,
    /// Whether the item rests on a provisional choice (a spec request).
    pub provisional: bool,
    /// The object this item belongs to (an index of the caller's object
    /// table), for hover info.
    pub object: Option<u32>,
    /// A tiled animation's stack: the item is its lowest copy, and the
    /// view decides how many copies above it are drawn (S-0109 claim 27).
    pub stack: Option<Stack>,
}

/// The vertical stack of copies of a tiled animation (S-0109 claim 27):
/// copy *j* is the item moved up by *j h* rows with its depth bias reduced
/// by *j h* (S-0102 claim 13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stack {
    /// The spacing *h* > 0: the stored rectangle height of image frame 0.
    pub spacing: i32,
    /// The world row *pᵧ* − ⌊*h*/2⌋ of the lowest copy's unshifted centre.
    pub base_row: i32,
}

impl Stack {
    /// The number of copies *C* in a view whose top row is world row `top`
    /// (S-0109 claim 27).
    pub fn copies(&self, top: i32) -> i32 {
        if self.spacing <= 0 {
            // design: render (#153) (no spacing above 0, which the builder never makes: the lowest copy alone)
            return 1;
        }
        // Exact in 64 bits for every 32-bit row (#153).
        let above = i64::from(self.base_row) - i64::from(top);
        if above < 0 {
            // spec: S-0109 claim 27 (C = 1 when pᵧ − ⌊h/2⌋ < 0)
            1
        } else {
            // spec: S-0109 claim 27 (C = ⌊(pᵧ − ⌊h/2⌋) / h⌋ + 2; both operands are non-negative here)
            // design: render (#153) (a count beyond the 32-bit range is the most it holds)
            i32::try_from(above / i64::from(self.spacing) + 2).unwrap_or(i32::MAX)
        }
    }
}

impl Item {
    /// The copies of this item drawn in a view whose top row is world row
    /// `top`, lowest first (S-0109 claim 27): the item alone unless it is a
    /// stack.
    pub fn copies(&self, top: i32) -> impl Iterator<Item = Item> + '_ {
        let n = self.stack.map_or(1, |s| s.copies(top));
        (0..n).map(move |j| self.copy(j))
    }

    /// Copy `j` of this item (S-0109 claim 27): the item itself for copy 0
    /// or an item that is not a stack.
    pub fn copy(&self, j: i32) -> Item {
        let h = self.stack.map_or(0, |s| s.spacing);
        let mut c = *self;
        // spec: S-0109 claim 27 (copy j is centred j·h rows above the lowest)
        c.y -= j * h;
        if let ItemDepth::Profile { bias, .. } = &mut c.depth {
            // spec: S-0102 claim 13 (tiled copy j: the bias reduced by exactly j·h)
            *bias -= j * h;
        }
        c
    }
}

/// A view of the scene: origin in world pixels, size, depth reference.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct View {
    /// World pixel at view pixel (0, 0) (S-0101: the view origin *O*).
    pub origin: (i32, i32),
    /// View size in pixels.
    pub size: (u32, u32),
    /// Depth reference *C* (S-0102 F1).
    pub reference: i32,
}

/// The bounding box of two view rectangles `[x, y, width, height]` and
/// the number of pixels inside that box covered by neither rectangle.
/// Backdrop copies and light uploads use the same merge cost. An edge
/// outside the coordinate range cannot be merged.
pub fn bounding_rect_with_waste(a: [u32; 4], b: [u32; 4]) -> Option<([u32; 4], u64)> {
    let (ax, ay) = (a[0].checked_add(a[2])?, a[1].checked_add(a[3])?);
    let (bx, by) = (b[0].checked_add(b[2])?, b[1].checked_add(b[3])?);
    let (x, y) = (a[0].min(b[0]), a[1].min(b[1]));
    let bounds = [x, y, ax.max(bx) - x, ay.max(by) - y];
    let overlap = u64::from(ax.min(bx).saturating_sub(a[0].max(b[0])))
        * u64::from(ay.min(by).saturating_sub(a[1].max(b[1])));
    let area = |r: [u32; 4]| u64::from(r[2]) * u64::from(r[3]);
    // Subtract the intersection first so even two full-size rectangles fit.
    let covered = area(a) - overlap + area(b);
    Some((bounds, area(bounds) - covered))
}

/// Which items to draw.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Filter {
    /// Groups shown.
    pub groups: Vec<Group>,
    /// Whether provisional items are drawn.
    pub provisional: bool,
}

impl Default for Filter {
    fn default() -> Self {
        Self {
            groups: Group::ALL.to_vec(),
            provisional: true,
        }
    }
}

impl Filter {
    /// Bitmask of [`Self::groups`], computed once per frame so per-item
    /// visibility checks are O(1) bit tests instead of `Vec::contains`.
    #[inline]
    pub fn group_mask(&self) -> u16 {
        let mut mask = 0u16;
        for &g in &self.groups {
            mask |= g.bit();
        }
        mask
    }

    /// Whether `item` passes the filter using precomputed `mask`
    /// ([`Self::group_mask`]).
    #[inline]
    pub fn shows_with_mask(&self, item: &Item, mask: u16) -> bool {
        (self.provisional || !item.provisional) && (mask & item.group.bit()) != 0
    }

    /// Whether the spot group `g` passes the filter using precomputed `mask`
    /// ([`Self::group_mask`]).
    #[inline]
    pub fn shows_spots_with_mask(&self, g: &SpotGroup, mask: u16) -> bool {
        (self.provisional || !g.provisional) && (mask & g.group.bit()) != 0
    }

    /// Whether `item` passes the filter.
    pub fn shows(&self, item: &Item) -> bool {
        (self.provisional || !item.provisional) && self.groups.contains(&item.group)
    }

    /// Whether the spot group `g` passes the filter.
    pub fn shows_spots(&self, g: &SpotGroup) -> bool {
        (self.provisional || !g.provisional) && self.groups.contains(&g.group)
    }
}

/// A scene.
#[derive(Clone, Debug, Default)]
pub struct Scene {
    /// Images (palette indices or coverage, 0 transparent; tile depth data too).
    pub images: Vec<IndexedImage>,
    /// Direct-colour images only. The key is the normal coverage image,
    /// followed in the atlas by RGB and a palette index. The flag
    /// says whether any pixel needs to sample the backdrop.
    pub(crate) colours: std::collections::BTreeMap<u32, bool>,
    /// Subset of `colours` whose RGBA plane stores `[mul_u8, spec_u8, 0,
    /// palette_index]` (enhanced smooth-lit palette shading) instead of
    /// literal RGB.
    pub(crate) shaded_palette: std::collections::BTreeSet<u32>,
    /// Integer texel density (`2..=4`) for images whose physical texels are a
    /// multiple of their logical 1× world dimensions (omitted means `1`).
    /// Keyed by image ID (for RGBA pairs, keyed only by the primary ID).
    pub(crate) scales: std::collections::BTreeMap<u32, u8>,
    /// RGBA images whose sampling density affects which items the painter
    /// emits. A missing density means it checked all possible reductions.
    /// The client rechecks these dependencies after synchronizing the atlas.
    pub coverage_scales: std::collections::BTreeMap<u32, Option<u8>>,
    /// Compositor grid used by the last object pass for scaled indexed
    /// coverage, or None if no decision depended on it. Indexed images
    /// share one target grid since the atlas never reduces them individually.
    pub indexed_coverage_scale: Option<u8>,
    /// Monotonic per-image rewrite generation (omitted means `0`), bumped
    /// whenever an existing image slot is rewritten or reused.
    generations: std::collections::BTreeMap<u32, u64>,
    /// Signed companion depth images.
    pub signed: Vec<SignedImage>,
    /// Palette rows (canonical 5-6-5 hi-colour).
    pub rows: Vec<Row565>,
    /// Parallel 24-bit RGB palette rows (un-quantized, for opt-in true-color
    /// presentation mode). Always matches `rows.len()` for rows added via
    /// [`Self::add_row`] / [`Self::add_row_rgb`].
    pub rows_rgb: Vec<[Rgb8; 256]>,
    /// Items in draw order: the cell pass, then the object pass.
    pub items: Vec<Item>,
    /// Number of leading items that belong to the cell pass.
    pub cell_pass_len: usize,
    /// Changed by whoever moves, adds, removes, or changes the image or
    /// stack of a cell-pass item, so that a renderer can keep its spatial
    /// cull of the cell pass while this, [`Scene::cell_pass_len`] and the
    /// sizes of the cell pass's images stay as they are (design: render
    /// (#113)). In-place same-size image pixel rewrites need no change here;
    /// in-place non-geometric attribute mutations (`paint`, `test`, `depth`,
    /// `group`, `provisional`) keep the cull and instead increment
    /// [`Scene::cell_pass_paint_rev`] (see [`Scene::cell_pass_items_mut`]).
    pub cell_pass_rev: u64,
    /// MUST be incremented on any non-geometric cell-pass attribute mutation
    /// (`paint`, `test`, `depth`, `group`, `provisional`) that keeps
    /// geometry and spatial buckets unchanged (or alongside
    /// [`Scene::cell_pass_rev`] when rebuilding the cell pass), so that a
    /// renderer can keep its built cell-pass instance prefix while this,
    /// [`Scene::cell_pass_rev`] and [`Scene::cell_pass_len`] stay unchanged.
    /// Prefer [`Scene::cell_pass_items_mut`] to update this automatically.
    pub cell_pass_paint_rev: u64,
    /// Single-pixel drawings placed between items ([`spots`]), sorted by
    /// [`SpotGroup::at`]; groups at the same place are drawn in list order.
    pub spots: Vec<SpotGroup>,
    /// The images rewritten in place by [`Scene::replace_image`]: each
    /// index with the value of [`Scene::rewrites`] at its last rewrite, so
    /// that an uploader can find those rewritten since it last looked.
    pub rewritten: std::collections::BTreeMap<u32, u64>,
    /// The number of in-place rewrites so far.
    pub rewrites: u64,
    /// The palette rows rewritten in place by [`Scene::replace_rows`]: each
    /// row with the value of [`Scene::row_rewrites`] at its last rewrite,
    /// so that an uploader can find those rewritten since it last looked
    /// (design: render (#107)).
    pub rows_rewritten: std::collections::BTreeMap<u32, u64>,
    /// The number of in-place row rewrites so far.
    pub row_rewrites: u64,
    /// [`Scene::rewritten`] by revision: each image's last rewrite only, so
    /// that an uploader reads those since it last looked without walking
    /// the others (design: perf (#549)).
    pub(crate) rewrite_order: std::collections::BTreeMap<u64, u32>,
    /// [`Scene::rows_rewritten`] by revision and row, each row's last
    /// rewrite only (design: perf (#549)).
    pub(crate) row_rewrite_order: std::collections::BTreeSet<(u64, u32)>,
    /// Biome fog parameters `[r, g, b, strength]` (`strength` in `0..=204`)
    /// applied to terrain-graded drawings where `light_alpha < 127`.
    pub biome_fog: [u8; 4],
}

impl Scene {
    /// Mutable slice of the cell-pass items, incrementing
    /// [`Self::cell_pass_paint_rev`] automatically so any non-geometric
    /// attribute mutation (`paint`, `test`, `depth`, `group`, `provisional`)
    /// invalidates cached cell-pass prefixes. Callers that change geometry,
    /// item count, images, or stacks must also increment
    /// [`Self::cell_pass_rev`].
    pub fn cell_pass_items_mut(&mut self) -> &mut [Item] {
        self.cell_pass_paint_rev = self.cell_pass_paint_rev.wrapping_add(1);
        let len = self.cell_pass_len.min(self.items.len());
        &mut self.items[..len]
    }

    /// Adds an image and returns its index.
    pub fn add_image(&mut self, image: IndexedImage) -> u32 {
        self.images.push(image);
        (self.images.len() - 1) as u32
    }

    /// Adds a palette-indexed image whose physical dimensions are `scale`
    /// times (`1..=4`) its logical 1× world dimensions.
    ///
    /// Returns `None` without mutating the scene when `scale` is outside
    /// `1..=4` or either physical dimension is not divisible by `scale`.
    pub fn add_image_scaled(&mut self, image: IndexedImage, scale: u8) -> Option<u32> {
        if !(1..=4).contains(&scale) {
            return None;
        }
        let s = u32::from(scale);
        let (w, h) = (image.width(), image.height());
        if (w > 0 || h > 0) && (!w.is_multiple_of(s) || !h.is_multiple_of(s)) {
            return None;
        }
        let id = self.add_image(image);
        if w > 0 && h > 0 && scale > 1 {
            self.scales.insert(id, scale);
        }
        Some(id)
    }

    /// Adds a straight-alpha RGBA frame. A missing or zero palette index
    /// means literal RGB. Indices 1–255 select the item's palette instead
    /// (for instance, an owner's colours), keeping the source alpha.
    /// The first image holds alpha for picking and depth. The second holds
    /// RGB and the index. Both use the same byte atlas and incremental
    /// uploads without increasing the cost of storing indexed images.
    /// Shadow and particle paints treat nonzero alpha as a binary mask.
    pub fn add_rgba(
        &mut self,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        indices: Option<&[u8]>,
    ) -> Option<u32> {
        self.put_rgba_scaled(None, width, height, 1, rgba, indices)
    }

    /// Adds a straight-alpha RGBA frame whose physical dimensions are `scale`
    /// times (`1..=4`) its logical 1× world dimensions.
    pub fn add_rgba_scaled(
        &mut self,
        width: u32,
        height: u32,
        scale: u8,
        rgba: Vec<u8>,
        indices: Option<&[u8]>,
    ) -> Option<u32> {
        self.put_rgba_scaled(None, width, height, scale, rgba, indices)
    }

    /// Stores both planes atomically at 1× logical density. A transient
    /// object-pass composite can reuse a previous pair. A 0 × 0 replacement
    /// frees its pixels but reserves both ids, keeping them out of the
    /// ordinary indexed image pool.
    pub fn put_rgba(
        &mut self,
        reuse: Option<u32>,
        width: u32,
        height: u32,
        rgba: Vec<u8>,
        indices: Option<&[u8]>,
    ) -> Option<u32> {
        self.put_rgba_scaled(reuse, width, height, 1, rgba, indices)
    }

    /// Stores both planes atomically at integer texel density `scale` (`1..=4`).
    /// Validates dimensions, divisibility, byte lengths and reuse eligibility
    /// before any mutation.
    pub fn put_rgba_scaled(
        &mut self,
        reuse: Option<u32>,
        width: u32,
        height: u32,
        scale: u8,
        mut rgba: Vec<u8>,
        indices: Option<&[u8]>,
    ) -> Option<u32> {
        if !(1..=4).contains(&scale) {
            return None;
        }
        let s = u32::from(scale);
        let n = (width as usize).checked_mul(height as usize)?;
        if (n == 0 && (reuse.is_none() || width != 0 || height != 0))
            || (n > 0 && (!width.is_multiple_of(s) || !height.is_multiple_of(s)))
            || reuse.is_some_and(|i| !self.is_rgba(i))
            || rgba.len() != n.checked_mul(4)?
            || indices.is_some_and(|i| i.len() != n)
        {
            return None;
        }
        let mut partial = false;
        let mask = rgba
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .enumerate()
            .map(|(i, pixel)| {
                partial |= matches!(pixel[3], 1..=254);
                std::mem::replace(&mut pixel[3], indices.map_or(0, |p| p[i]))
            })
            .collect();
        let bytes = IndexedImage::new(width.checked_mul(4)?, height, rgba).ok()?;
        let coverage = IndexedImage::new(width, height, mask).ok()?;
        let id = if let Some(id) = reuse {
            self.images[id as usize] = coverage;
            self.images[id as usize + 1] = bytes;
            self.note_rewrite(id);
            self.note_rewrite(id + 1);
            id
        } else {
            let id = self.add_image(coverage);
            self.add_image(bytes);
            id
        };
        self.colours.insert(id, partial);
        self.shaded_palette.remove(&id);
        if n == 0 || scale == 1 {
            self.scales.remove(&id);
        } else {
            self.scales.insert(id, scale);
        }
        Some(id)
    }

    /// Stores both planes atomically at integer texel density `scale` (`1..=4`),
    /// taking ownership of optional `indices` (`N` bytes) and swapping each
    /// pixel's alpha byte with its palette/team index IN PLACE so no extra
    /// `N`-byte coverage buffer is allocated (exact `5N` bytes total).
    pub fn put_rgba_scaled_owned(
        &mut self,
        reuse: Option<u32>,
        width: u32,
        height: u32,
        scale: u8,
        mut rgba: Vec<u8>,
        indices: Option<Vec<u8>>,
    ) -> Option<u32> {
        if !(1..=4).contains(&scale) {
            return None;
        }
        let s = u32::from(scale);
        let n = (width as usize).checked_mul(height as usize)?;
        if (n == 0 && (reuse.is_none() || width != 0 || height != 0))
            || (n > 0 && (!width.is_multiple_of(s) || !height.is_multiple_of(s)))
            || reuse.is_some_and(|i| !self.is_rgba(i))
            || rgba.len() != n.checked_mul(4)?
            || indices.as_ref().is_some_and(|i| i.len() != n)
        {
            return None;
        }
        let mut partial = false;
        let mask = match indices {
            Some(mut idx_buf) => {
                for (pixel, slot) in rgba
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(idx_buf.iter_mut())
                {
                    partial |= matches!(pixel[3], 1..=254);
                    std::mem::swap(&mut pixel[3], slot);
                }
                idx_buf
            }
            None => rgba
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .map(|pixel| {
                    partial |= matches!(pixel[3], 1..=254);
                    std::mem::replace(&mut pixel[3], 0)
                })
                .collect(),
        };
        let bytes = IndexedImage::new(width.checked_mul(4)?, height, rgba).ok()?;
        let coverage = IndexedImage::new(width, height, mask).ok()?;
        let id = if let Some(id) = reuse {
            self.images[id as usize] = coverage;
            self.images[id as usize + 1] = bytes;
            self.note_rewrite(id);
            self.note_rewrite(id + 1);
            id
        } else {
            let id = self.add_image(coverage);
            self.add_image(bytes);
            id
        };
        self.colours.insert(id, partial);
        self.shaded_palette.remove(&id);
        if n == 0 || scale == 1 {
            self.scales.remove(&id);
        } else {
            self.scales.insert(id, scale);
        }
        Some(id)
    }

    /// Frees the coverage (`id`) and RGBA (`id + 1`) pixel buffers of an
    /// existing direct-colour pair immediately while preserving its RGBA tag
    /// in `self.colours` so `id` can be reused in place. Returns the exact
    /// number of freed pixel bytes.
    pub fn clear_image_slot_preserving_rgba_tag(&mut self, id: u32) -> usize {
        let i = id as usize;
        if !self.is_rgba(id) || i + 1 >= self.images.len() {
            return 0;
        }
        let freed = self.images[i].pixels().len() + self.images[i + 1].pixels().len();
        self.images[i] = IndexedImage::empty();
        self.images[i + 1] = IndexedImage::empty();
        self.colours.insert(id, false);
        self.shaded_palette.remove(&id);
        self.scales.remove(&id);
        self.note_rewrite(id);
        self.note_rewrite(id + 1);
        freed
    }

    /// Stores an enhanced smooth-shaded palette image pair (`rgba` holds
    /// `[mul_u8, spec_u8, 0, coverage_alpha]`, `indices` holds the base
    /// palette index `1..=255` for each opaque pixel) at density `scale`
    /// (`1..=4`). Reuses an existing RGBA pair slot when `reuse` is `Some`.
    pub fn put_shaded_palette_scaled(
        &mut self,
        reuse: Option<u32>,
        width: u32,
        height: u32,
        scale: u8,
        rgba: Vec<u8>,
        indices: &[u8],
    ) -> Option<u32> {
        let id = self.put_rgba_scaled(reuse, width, height, scale, rgba, Some(indices))?;
        if width > 0 && height > 0 {
            self.shaded_palette.insert(id);
        } else {
            self.shaded_palette.remove(&id);
        }
        Some(id)
    }

    /// Whether `id` is an enhanced shaded-palette RGBA pair.
    pub fn is_shaded_palette(&self, id: u32) -> bool {
        self.shaded_palette.contains(&id)
    }

    /// Integer texel density (`1..=4`) of image `id`.
    pub fn image_scale(&self, id: u32) -> u8 {
        self.scales.get(&id).copied().unwrap_or(1)
    }

    /// Logical 1× world dimensions `(width, height)` of image `id`.
    pub fn logical_size(&self, id: u32) -> (u32, u32) {
        let Some(img) = self.images.get(id as usize) else {
            return (0, 0);
        };
        let s = u32::from(self.image_scale(id));
        (img.width() / s, img.height() / s)
    }

    /// Rewrite generation of image `id` (`0` before any in-place rewrite).
    pub fn image_generation(&self, id: u32) -> u64 {
        self.generations.get(&id).copied().unwrap_or(0)
    }

    /// Alias for [`Self::image_generation`].
    pub fn image_gen(&self, id: u32) -> u64 {
        self.image_generation(id)
    }

    /// Whether the scene holds any image whose texel density exceeds 1×.
    pub fn has_scaled_images(&self) -> bool {
        !self.scales.is_empty()
    }

    /// Straight RGB and optional palette index (0 for literal RGB) in
    /// the same order as the alpha bytes in the coverage image.
    pub fn rgb_indices(&self, id: u32) -> Option<&[[u8; 4]]> {
        self.is_rgba(id)
            .then(|| self.images[id as usize + 1].pixels().as_chunks::<4>().0)
    }

    /// Whether this image has its own colours in addition to its coverage.
    pub fn is_rgba(&self, id: u32) -> bool {
        self.colours.contains_key(&id)
    }

    fn immutable(&self, id: u32) -> bool {
        !self.colours.is_empty() && (self.is_rgba(id) || self.is_rgba(id.saturating_sub(1)))
    }

    /// Replaces image `id` in place with `image` of the same size, and
    /// records the rewrite. Returns false, changing nothing, when there is
    /// no such image, the sizes differ or it belongs to a direct-colour pair.
    pub fn replace_image(&mut self, id: u32, image: IndexedImage) -> bool {
        if self.immutable(id) {
            return false;
        }
        let Some(old) = self.images.get_mut(id as usize) else {
            return false;
        };
        if (old.width(), old.height()) != (image.width(), image.height()) {
            return false;
        }
        *old = image;
        self.scales.remove(&id);
        self.note_rewrite(id);
        true
    }

    /// Records a rewrite of image `id` (design: perf (#549): in both
    /// orders).
    fn note_rewrite(&mut self, id: u32) {
        self.rewrites += 1;
        *self.generations.entry(id).or_insert(0) += 1;
        if let Some(scale) = self.coverage_scales.get_mut(&id) {
            *scale = None;
        }
        if let Some(was) = self.rewritten.insert(id, self.rewrites) {
            self.rewrite_order.remove(&was);
        }
        self.rewrite_order.insert(self.rewrites, id);
    }

    /// Replaces image `id` in place with `image` of any size, and records
    /// the rewrite; an uploader moves it when its size changed (design:
    /// render (#104, #105)). A 0 × 0 `image` releases the old one's pixels.
    /// Returns false for a missing image or either half of a direct-colour pair.
    pub fn resize_image(&mut self, id: u32, image: IndexedImage) -> bool {
        self.resize_image_scaled(id, image, 1)
    }

    /// Replaces image `id` in place with a palette-indexed `image` at integer
    /// texel density `scale` (`1..=4`), and records the rewrite. A 0 × 0
    /// `image` releases the old one's pixels and resets density to 1×.
    /// Returns false without mutating the scene for an invalid `scale`,
    /// non-divisible dimensions, a missing image, or either half of a
    /// direct-colour pair.
    pub fn resize_image_scaled(&mut self, id: u32, image: IndexedImage, scale: u8) -> bool {
        if !(1..=4).contains(&scale) || self.immutable(id) {
            return false;
        }
        let s = u32::from(scale);
        let (w, h) = (image.width(), image.height());
        if (w > 0 || h > 0) && (!w.is_multiple_of(s) || !h.is_multiple_of(s)) {
            return false;
        }
        let Some(old) = self.images.get_mut(id as usize) else {
            return false;
        };
        *old = image;
        if w == 0 || h == 0 || scale == 1 {
            self.scales.remove(&id);
        } else {
            self.scales.insert(id, scale);
        }
        self.note_rewrite(id);
        true
    }

    /// The images rewritten since revision `seen`, in index order (design:
    /// perf (#549)).
    pub(crate) fn rewritten_since(&self, seen: u64) -> Vec<u32> {
        let mut ids: Vec<u32> = self
            .rewrite_order
            .range(seen.saturating_add(1)..)
            .map(|(_, &id)| id)
            .collect();
        ids.sort_unstable();
        ids
    }

    /// The palette rows rewritten since row revision `seen`, in row order
    /// (design: perf (#549)).
    pub(crate) fn rows_rewritten_since(&self, seen: u64) -> Vec<u32> {
        let mut rows: Vec<u32> = self
            .row_rewrite_order
            .range((seen.saturating_add(1), 0)..)
            .map(|&(_, r)| r)
            .collect();
        rows.sort_unstable();
        rows
    }

    /// The images the scene holds (those with pixels) and their pixels:
    /// the benchmark's gauges (#105).
    pub fn held(&self) -> (usize, u64) {
        self.images
            .iter()
            .map(|i| u64::from(i.width()) * u64::from(i.height()))
            .filter(|&px| px > 0)
            .fold((0, 0), |(n, sum), px| (n + 1, sum + px))
    }

    /// Adds a palette row and returns its index.
    pub fn add_row(&mut self, row: Row565) -> usize {
        self.rows.push(row);
        self.rows_rgb.push(std::array::from_fn(|i| {
            let (r, g, b) = expand565(row[i]);
            Rgb8::new(r, g, b)
        }));
        self.rows.len() - 1
    }

    /// Adds a palette row with its full 24-bit RGB entries alongside the
    /// canonical 5-6-5 row, returning its index.
    pub fn add_row_rgb(&mut self, rgb: [Rgb8; 256]) -> usize {
        self.rows.push(row565(&rgb));
        self.rows_rgb.push(rgb);
        self.rows.len() - 1
    }

    /// Returns the 24-bit RGB entries for row `r`, falling back to expanded
    /// 5-6-5 when `rows_rgb` was not populated directly.
    pub fn row_rgb(&self, r: usize) -> [Rgb8; 256] {
        if let Some(rgb) = self.rows_rgb.get(r) {
            *rgb
        } else if let Some(row) = self.rows.get(r) {
            std::array::from_fn(|i| {
                let (r, g, b) = expand565(row[i]);
                Rgb8::new(r, g, b)
            })
        } else {
            [Rgb8::default(); 256]
        }
    }

    /// Replaces the rows from `base` on with `rows` in place, and records
    /// the rewrite so that an uploader writes them again (design: render
    /// (#107)). Returns false, changing nothing, when they do not all exist.
    pub fn replace_rows(&mut self, base: usize, rows: &[Row565]) -> bool {
        let Some(old) = self.rows.get_mut(base..base + rows.len()) else {
            return false;
        };
        old.copy_from_slice(rows);
        if self.rows_rgb.len() < self.rows.len() {
            let start = self.rows_rgb.len();
            for row in &self.rows[start..] {
                self.rows_rgb.push(std::array::from_fn(|i| {
                    let (r, g, b) = expand565(row[i]);
                    Rgb8::new(r, g, b)
                }));
            }
        }
        for (dst, src) in self.rows_rgb[base..base + rows.len()].iter_mut().zip(rows) {
            *dst = std::array::from_fn(|i| {
                let (r, g, b) = expand565(src[i]);
                Rgb8::new(r, g, b)
            });
        }
        self.record_row_rewrites(base, rows.len());
        true
    }

    /// Replaces the rows from `base` on with full 24-bit RGB rows (updating
    /// canonical 5-6-5 rows in lockstep).
    pub fn replace_rows_rgb(&mut self, base: usize, rows: &[[Rgb8; 256]]) -> bool {
        let Some(old) = self.rows.get_mut(base..base + rows.len()) else {
            return false;
        };
        for (dst, src) in old.iter_mut().zip(rows) {
            *dst = row565(src);
        }
        if self.rows_rgb.len() < self.rows.len() {
            let start = self.rows_rgb.len();
            for row in &self.rows[start..] {
                self.rows_rgb.push(std::array::from_fn(|i| {
                    let (r, g, b) = expand565(row[i]);
                    Rgb8::new(r, g, b)
                }));
            }
        }
        self.rows_rgb[base..base + rows.len()].copy_from_slice(rows);
        self.record_row_rewrites(base, rows.len());
        true
    }

    fn record_row_rewrites(&mut self, base: usize, len: usize) {
        self.row_rewrites += 1;
        for r in base..base + len {
            let r = r as u32;
            if let Some(was) = self.rows_rewritten.insert(r, self.row_rewrites) {
                self.row_rewrite_order.remove(&(was, r));
            }
            self.row_rewrite_order.insert((self.row_rewrites, r));
        }
    }

    /// The world rectangle (left, top, right, bottom; right and bottom
    /// exclusive) of `item`, in 1× logical world pixels.
    pub fn bounds(&self, item: &Item) -> (i32, i32, i32, i32) {
        let (w, h) = self.logical_size(item.image);
        (item.x, item.y, item.x + w as i32, item.y + h as i32)
    }

    /// The copies `j` of `item` (S-0109 claim 27) whose bounds may meet a
    /// view at `origin` of `size`, lowest first: every copy whose bounds
    /// meet it is in the range, so leaving out the others leaves out only
    /// copies that draw no pixel (S-0101 F4b). An item that is not a stack
    /// is its copy 0, whatever its bounds. design: render (#127): the range
    /// is found directly, not by walking every copy the view's top row gives
    /// the stack.
    pub fn copies_in(&self, item: &Item, origin: (i32, i32), size: (u32, u32)) -> Range<i32> {
        let Some(s) = item.stack else {
            return 0..1;
        };
        let count = s.copies(origin.1);
        if s.spacing <= 0 || count <= 1 {
            return 0..count;
        }
        let (l, _, r, _) = self.bounds(item);
        let (ox, oy) = (i64::from(origin.0), i64::from(origin.1));
        let (w, rows) = (i64::from(size.0), i64::from(size.1));
        // Every copy has the item's columns.
        if i64::from(r) <= ox || i64::from(l) >= ox + w {
            return 0..0;
        }
        let tall = i64::from(self.logical_size(item.image).1);
        let (y, spacing) = (i64::from(item.y), i64::from(s.spacing));
        // Copy j spans rows y − j·h .. y − j·h + tall: it meets the view's rows
        // when y − j·h < oy + rows, j > (y − oy − rows) / h, and when
        // y − j·h + tall > oy, j < (y + tall − oy) / h.
        let first = (y - oy - rows).div_euclid(spacing) + 1;
        let end = (y + tall - oy + spacing - 1).div_euclid(spacing);
        let clamp = |v: i64| v.clamp(0, i64::from(count)) as i32;
        clamp(first)..clamp(end).max(clamp(first))
    }

    /// Whether `item`'s rectangle contains world pixel `(x, y)`; the cheap
    /// tests on the item's corner come before the image's size is read.
    fn covers(&self, item: &Item, x: i32, y: i32) -> bool {
        if x < item.x || y < item.y {
            return false;
        }
        let (_, _, r, b) = self.bounds(item);
        x < r && y < b
    }

    /// Whether `item`'s image pixel at world pixel `(x, y)` is there and not
    /// transparent.
    fn opaque_at(&self, item: &Item, x: i32, y: i32) -> bool {
        if !self.covers(item, x, y) {
            return false;
        }
        let img = &self.images[item.image as usize];
        let (lw, lh) = self.logical_size(item.image);
        let (ix, iy) = ((x - item.x) as u32, (y - item.y) as u32);
        let tx = compose::center_texel(ix, lw, img.width());
        let ty = compose::center_texel(iy, lh, img.height());
        img.get(tx, ty).is_some_and(|v| v != 0)
    }

    /// Composites the scene for `view` on the CPU.
    pub fn compose(&self, view: &View, filter: &Filter, quirks: &ComposeQuirks) -> Frame {
        self.compose_lit(view, filter, quirks, None)
    }

    /// Composites the scene for `view` on the CPU with the light-alpha
    /// values `alpha` of the view's pixels (S-0110 claims 5 and 6; `None`:
    /// 127 everywhere).
    pub fn compose_lit(
        &self,
        view: &View,
        filter: &Filter,
        quirks: &ComposeQuirks,
        alpha: Option<Vec<u8>>,
    ) -> Frame {
        let (ox, oy) = view.origin;
        let (w, h) = view.size;
        let mut frame = Frame::new(w, h, oy, view.reference);
        frame.set_biome_fog(self.biome_fog);
        if let Some(a) = alpha {
            frame.set_light_alpha(a);
        }
        let mask = filter.group_mask();
        let mut spots = self.spots.iter().peekable();
        for (n, item) in self.items.iter().enumerate() {
            while let Some(g) = spots.next_if(|g| g.at <= n) {
                if filter.shows_spots_with_mask(g, mask) {
                    spots::apply(&mut frame, g, (ox, oy));
                }
            }
            if !filter.shows_with_mask(item, mask) {
                continue;
            }
            // design: render (#127): only the copies that may meet the view
            for j in self.copies_in(item, (ox, oy), (w, h)) {
                let _ = self.draw_item(&mut frame, &item.copy(j), (ox, oy), quirks);
            }
        }
        for g in spots.filter(|g| filter.shows_spots_with_mask(g, mask)) {
            spots::apply(&mut frame, g, (ox, oy));
        }
        frame
    }

    /// Draws one item (one copy of a stack) into `frame` for a view with
    /// origin `(ox, oy)`, unless its bounds miss the view, and returns how
    /// many of its pixels were painted.
    fn draw_item(
        &self,
        frame: &mut Frame,
        item: &Item,
        (ox, oy): (i32, i32),
        quirks: &ComposeQuirks,
    ) -> usize {
        let (w, h) = (frame.width as i32, frame.height as i32);
        let (l, t, r, b) = self.bounds(item);
        if r <= ox || b <= oy || l >= ox + w || t >= oy + h {
            return 0;
        }
        let depth = match item.depth {
            ItemDepth::Tile {
                depth,
                reference_row,
            } => DepthSource::Tile {
                tile_depth: depth.map(|i| &self.images[i as usize]),
                reference_row: reference_row - oy,
            },
            ItemDepth::Profile {
                profile,
                bias,
                companion,
            } => DepthSource::Profile {
                profile,
                bias,
                companion: companion
                    .map(|(i, cx, cy)| (&self.signed[i as usize], cx - ox, cy - oy)),
            },
        };
        let d = Drawing {
            image: &self.images[item.image as usize],
            x: item.x - ox,
            y: item.y - oy,
            test: item.test,
            depth,
            paint: item.paint,
        };
        let colours = if item.paint.uses_image_colour() {
            self.rgb_indices(item.image)
        } else {
            None
        };
        let logical = self.logical_size(item.image);
        let shaded_palette = self.is_shaded_palette(item.image);
        frame.draw_with_rgba_scaled_mode(&d, &self.rows, quirks, colours, shaded_palette, logical)
    }

    /// Every item (index into [`Scene::items`], draw order) whose image has a
    /// non-transparent pixel at world pixel `(x, y)`, shadows included: the
    /// debug trace of what covers a screen point. Transparency is the
    /// compositor's (#479): index 0 is transparent except inside a tile
    /// diamond's shape.
    pub fn items_at(&self, x: i32, y: i32, top: i32) -> Vec<usize> {
        let covers = |item: &Item| {
            item.copies(top).any(|c| {
                let (l, t, r, b) = self.bounds(&c);
                if x < l || y < t || x >= r || y >= b {
                    return false;
                }
                let (ix, iy) = (x - l, y - t);
                // spec: S-0104 claim 6 (entry 0 is transparent in every row); S-0010 claim 22 (a
                // diamond has no transparent index), as `Frame::draw` paints them
                let diamond = matches!(c.paint, Paint::Diamond(_) | Paint::LitDiamond(_));
                let img = &self.images[c.image as usize];
                let (lw, lh) = self.logical_size(c.image);
                let tx = compose::center_texel(ix as u32, lw, img.width());
                let ty = compose::center_texel(iy as u32, lh, img.height());
                img.get(tx, ty)
                    .is_some_and(|v| v != 0 || (diamond && compose::in_diamond(ix, iy)))
            })
        };
        (0..self.items.len())
            .filter(|&i| covers(&self.items[i]))
            .collect()
    }

    /// The object shown at world pixel `(x, y)` of `view`: the compositor is
    /// replayed for that one pixel, every item that `filter` shows in draw
    /// order (the copies of a stack for the view's top row, S-0109 claim 27),
    /// and the last item with an object whose pixel there passed every test
    /// of the drawing wins (S-0102 claims 9, 10, 25 and 31: a pixel that
    /// failed the depth test or lies outside its companion depth image was
    /// not drawn).
    ///
    /// design: render (#68, #69): shadows and the status extras (health bars,
    /// insignias, pips; S-0111 claim 20, a drawing on the view is not a place
    /// of its own) never supply the object, and an item without an object
    /// (an effect) drawn over an object does not hide it. Spots never write
    /// depth (S-0518 claim 20), so they are not replayed.
    pub fn object_at(
        &self,
        x: i32,
        y: i32,
        view: &View,
        filter: &Filter,
        quirks: &ComposeQuirks,
    ) -> Option<u32> {
        let top = view.origin.1;
        let candidate = |item: &Item| {
            item.object
                .filter(|_| item.paint != Paint::Shadow && item.group != Group::Status)
        };
        // design: render (#68): only an item that can supply the object and has an opaque pixel
        // at the point can win, so the replay ends at the last such item, and there is none at
        // all when no such item exists (over open ground the pick costs one cheap pass that
        // skips the items without an object, as before #68).
        // design: render (#120): the pixel test before the filter's group lookup (the same
        // answer: the three tests have no side effects)
        let last = self.items.iter().rposition(|item| {
            candidate(item).is_some()
                && item.copies(top).any(|c| self.opaque_at(&c, x, y))
                && filter.shows(item)
        })?;
        let mut frame = Frame::new(1, 1, y, view.reference);
        let mut found = None;
        for item in &self.items[..=last] {
            // Only the items with a copy over the point can paint it.
            if !item.copies(top).any(|c| self.covers(&c, x, y)) || !filter.shows(item) {
                continue;
            }
            let candidate = candidate(item);
            for copy in item.copies(top) {
                let painted = self.draw_item(&mut frame, &copy, (x, y), quirks);
                if painted > 0 && candidate.is_some() {
                    found = candidate;
                }
            }
        }
        found
    }
}

/// Re-export for builders.
pub use compose::Profile as DepthProfile;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rectangle_waste_counts_an_intersection_once_even_at_maximum_size() {
        let full = [0, 0, u32::MAX, u32::MAX];
        assert_eq!(bounding_rect_with_waste(full, full), Some((full, 0)));
        assert_eq!(
            bounding_rect_with_waste([0, 0, 200, 200], [50, 50, 200, 200]),
            Some(([0, 0, 250, 250], 5000))
        );
        assert_eq!(bounding_rect_with_waste(full, [u32::MAX, 0, 1, 1]), None);
        assert_eq!(bounding_rect_with_waste([0, u32::MAX, 1, 1], full), None);
    }

    /// design: perf (#549): the images and rows read by revision are those
    /// the per-index maps give as rewritten since, in index order, at every
    /// point of a run of rewrites, repeated ones among them.
    #[test]
    fn rewrites_since_agree_with_the_maps() {
        let mut s = Scene::default();
        for k in 0..40u16 {
            s.add_row([k; 256]);
        }
        for _ in 0..30 {
            s.add_image(IndexedImage::new(2, 2, vec![1; 4]).unwrap());
        }
        let mut seen = (0, 0);
        for step in 0..200u32 {
            let id = step * 7 % 30;
            if step % 3 == 0 {
                assert!(s.resize_image(id, IndexedImage::new(1, 3, vec![2; 3]).unwrap()));
            } else {
                assert!(s.replace_image(id, IndexedImage::new(2, 2, vec![3; 4]).unwrap()));
            }
            let base = (step * 11 % 35) as usize;
            let rows = s.rows[base..base + 5].to_vec();
            assert!(s.replace_rows(base, &rows));
            if step % 9 == 0 {
                let want: Vec<u32> = s
                    .rewritten
                    .iter()
                    .filter(|&(_, &at)| at > seen.0)
                    .map(|(&id, _)| id)
                    .collect();
                assert_eq!(s.rewritten_since(seen.0), want, "images, step {step}");
                let want: Vec<u32> = s
                    .rows_rewritten
                    .iter()
                    .filter(|&(_, &at)| at > seen.1)
                    .map(|(&r, _)| r)
                    .collect();
                assert_eq!(s.rows_rewritten_since(seen.1), want, "rows, step {step}");
                seen = (s.rewrites, s.row_rewrites);
            }
        }
        assert_eq!(
            s.rewrite_order.len(),
            s.rewritten.len(),
            "one entry an image"
        );
        assert_eq!(
            s.row_rewrite_order.len(),
            s.rows_rewritten.len(),
            "one entry a row"
        );
    }

    /// spec: S-0102 F1 (depth tied to world rows: scrolling keeps a world row's depth)
    #[test]
    fn scrolling_keeps_world_depth() {
        let mut s = Scene::default();
        let img = s.add_image(IndexedImage::new(2, 2, vec![1; 4]).unwrap());
        let row = s.add_row([0xFFFF; 256]);
        s.items.push(Item {
            image: img,
            x: 10,
            y: 20,
            test: DepthTest::Writer,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: None,
            },
            paint: Paint::Row(row),
            group: Group::Overlays,
            provisional: false,
            object: Some(7),
            stack: None,
        });
        let c = compose::DEPTH_REFERENCE;
        let a = s.compose(
            &View {
                origin: (0, 0),
                size: (32, 32),
                reference: c,
            },
            &Filter::default(),
            &ComposeQuirks::default(),
        );
        let b = s.compose(
            &View {
                origin: (5, 7),
                size: (32, 32),
                reference: c,
            },
            &Filter::default(),
            &ComposeQuirks::default(),
        );
        assert_eq!(
            a.depth[(20 * 32 + 10) as usize],
            b.depth[(13 * 32 + 5) as usize]
        );
        assert_eq!(pick(&s, 11, 21, 0), Some(7));
        assert_eq!(pick(&s, 12, 21, 0), None);
    }

    /// The debug pixel trace lists every item with a non-transparent pixel at a point, in draw
    /// order, shadows and objectless items included, where `object_at` names only the topmost
    /// object (a presentation diagnostic: it cites no behaviour).
    #[test]
    fn items_at_lists_every_covering_item() {
        let mut s = Scene::default();
        let solid = s.add_image(IndexedImage::new(2, 2, vec![1; 4]).unwrap());
        let hole = s.add_image(IndexedImage::new(2, 2, vec![0, 1, 1, 1]).unwrap());
        let row = s.add_row([0xFFFF; 256]);
        let item = |image, x, paint, object| Item {
            image,
            x,
            y: 0,
            test: DepthTest::Writer,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: None,
            },
            paint,
            group: Group::Overlays,
            provisional: false,
            object,
            stack: None,
        };
        s.items.push(item(solid, 0, Paint::Row(row), Some(1)));
        s.items.push(item(solid, 1, Paint::Shadow, Some(2)));
        s.items.push(item(hole, 0, Paint::Row(row), None));
        // (0, 0): the solid body and nothing else (the hole's pixel there is transparent).
        assert_eq!(s.items_at(0, 0, 0), vec![0]);
        // (1, 0): the body, the shadow and the objectless item; the topmost object ignores shadows.
        assert_eq!(s.items_at(1, 0, 0), vec![0, 1, 2]);
        assert_eq!(pick(&s, 1, 0, 0), Some(1));
        // Outside every image: nothing.
        assert!(s.items_at(5, 0, 0).is_empty());
    }

    /// #479: the debug pixel trace follows the compositor's transparency rule. A tile diamond
    /// paints palette index 0 inside its diamond shape, so the trace lists it there; outside the
    /// shape (a corner of the 60 × 29 box) index 0 stays transparent, and an ordinary sprite's
    /// index 0 is transparent everywhere.
    /// spec: S-0010 claim 22 (a diamond's 900 pixels have no transparent index), S-0104 claim 6
    /// (entry 0 is transparent in every row)
    #[test]
    fn items_at_lists_a_diamond_where_index_zero_is_painted() {
        use compose::{DIAMOND_ROWS, DIAMOND_WIDTH, Shade};
        let view = View {
            origin: (0, 0),
            size: (DIAMOND_WIDTH as u32, DIAMOND_ROWS as u32),
            reference: compose::DEPTH_REFERENCE,
        };
        let pixel = |f: &Frame, x: i32, y: i32| f.color[(y * DIAMOND_WIDTH + x) as usize];
        let empty = Scene::default().compose(&view, &Filter::default(), &ComposeQuirks::default());
        for (paint, diamond) in [
            (Paint::Diamond(0), true),
            (Paint::LitDiamond(Shade::new(0, 1, 1000)), true),
            (Paint::Row(0), false),
        ] {
            let mut s = Scene::default();
            let zeros = s.add_image(
                IndexedImage::new(
                    DIAMOND_WIDTH as u32,
                    DIAMOND_ROWS as u32,
                    vec![0; (DIAMOND_WIDTH * DIAMOND_ROWS) as usize],
                )
                .unwrap(),
            );
            s.add_row([0xF800; 256]);
            s.items.push(Item {
                image: zeros,
                x: 0,
                y: 0,
                test: DepthTest::Ignore,
                depth: ItemDepth::Profile {
                    profile: Profile::Flat,
                    bias: 0,
                    companion: None,
                },
                paint,
                group: Group::Tiles,
                provisional: false,
                object: None,
                stack: None,
            });
            let f = s.compose(&view, &Filter::default(), &ComposeQuirks::default());
            // (30, 0) is inside row 0 of the diamond (columns 28 to 31); (0, 0) is outside it.
            assert_eq!(
                pixel(&f, 30, 0) != pixel(&empty, 30, 0),
                diamond,
                "{paint:?}: the compositor paints index 0 inside the diamond only for a diamond"
            );
            assert_eq!(
                pixel(&f, 0, 0),
                pixel(&empty, 0, 0),
                "{paint:?}: the corner"
            );
            assert_eq!(
                s.items_at(30, 0, 0),
                if diamond { vec![0] } else { vec![] },
                "{paint:?}: the trace inside the diamond"
            );
            assert!(s.items_at(0, 0, 0).is_empty(), "{paint:?}: the corner");
        }
    }

    /// A one-pixel item at world pixel (0, 0) with depth bias `bias` (smaller is nearer).
    fn pick_item(image: u32, paint: Paint, test: DepthTest, bias: i32, object: u32) -> Item {
        Item {
            image,
            x: 0,
            y: 0,
            test,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias,
                companion: None,
            },
            paint,
            group: Group::Vehicles,
            provisional: false,
            object: Some(object),
            stack: None,
        }
    }

    /// The colour the CPU compositor shows at world pixel (0, 0).
    fn shown_at_origin(s: &Scene) -> u16 {
        s.compose(
            &View {
                origin: (0, 0),
                size: (1, 1),
                reference: compose::DEPTH_REFERENCE,
            },
            &Filter::default(),
            &ComposeQuirks::default(),
        )
        .color[0]
    }

    /// The object picked at world pixel `(x, y)` in a view whose top row is world row `top`.
    fn pick(s: &Scene, x: i32, y: i32, top: i32) -> Option<u32> {
        let view = View {
            origin: (0, top),
            size: (64, 64),
            reference: compose::DEPTH_REFERENCE,
        };
        s.object_at(x, y, &view, &Filter::default(), &ComposeQuirks::default())
    }

    /// #68: the pointer picks the object drawn at the pixel. spec: S-0102 claims 9 and 10, F2
    /// (a reader is drawn only where its depth is below the stored depth, so a farther reader
    /// after a nearer writer is not drawn there); design: render (#68) (the pick follows that
    /// drawing)
    #[test]
    fn object_at_follows_the_depth_test() {
        let mut s = Scene::default();
        let img = s.add_image(IndexedImage::new(1, 1, vec![1]).unwrap());
        let near = s.add_row([0x1111; 256]);
        let far = s.add_row([0x2222; 256]);
        s.items
            .push(pick_item(img, Paint::Row(near), DepthTest::Writer, 0, 1));
        s.items
            .push(pick_item(img, Paint::Row(far), DepthTest::Reader, 10, 2));
        assert_eq!(
            shown_at_origin(&s),
            0x1111,
            "the reader fails the depth test"
        );
        assert_eq!(pick(&s, 0, 0, 0), Some(1));
        // A nearer reader is drawn, and picked.
        s.items[1] = pick_item(img, Paint::Row(far), DepthTest::Reader, -10, 2);
        assert_eq!(shown_at_origin(&s), 0x2222);
        assert_eq!(pick(&s, 0, 0, 0), Some(2));
    }

    /// #68: a body pixel its companion depth image does not cover is not drawn, so it is not
    /// picked. spec: S-0102 claim 31, F5 (not drawn and no depth written); design: render (#68)
    #[test]
    fn object_at_skips_pixels_outside_the_companion() {
        let mut s = Scene::default();
        let img = s.add_image(IndexedImage::new(1, 1, vec![1]).unwrap());
        let row = s.add_row([0x1111; 256]);
        let other = s.add_row([0x2222; 256]);
        s.signed.push(SignedImage {
            width: 1,
            height: 1,
            values: vec![0],
        });
        s.items
            .push(pick_item(img, Paint::Row(row), DepthTest::Writer, 0, 1));
        let mut clipped = pick_item(img, Paint::Row(other), DepthTest::Writer, -10, 2);
        // The companion lies one pixel to the right of the body's only pixel.
        clipped.depth = ItemDepth::Profile {
            profile: Profile::Flat,
            bias: -10,
            companion: Some((0, 1, 0)),
        };
        s.items.push(clipped);
        assert_eq!(shown_at_origin(&s), 0x1111);
        assert_eq!(pick(&s, 0, 0, 0), Some(1));
    }

    /// #69: health bars, brackets, pips and group numbers are drawings on the view, not a place
    /// of their own: the pick finds the body under them. spec: S-0111 Terms (pointer object: the
    /// object the pointer is on) and claim 20 (a drawing on the view is not a place of its own)
    #[test]
    fn object_at_passes_over_status_extras() {
        let mut s = Scene::default();
        let img = s.add_image(IndexedImage::new(1, 1, vec![1]).unwrap());
        let row = s.add_row([0x1111; 256]);
        s.items
            .push(pick_item(img, Paint::Row(row), DepthTest::Reader, 0, 1));
        let mut bar = pick_item(img, Paint::Row(row), DepthTest::Ignore, 0, 2);
        bar.group = Group::Status;
        s.items.push(bar);
        assert_eq!(pick(&s, 0, 0, 0), Some(1));
        // A status extra alone over empty ground names no object.
        s.items.remove(0);
        assert_eq!(pick(&s, 0, 0, 0), None);
    }

    /// design: render (#153) (a stack with no spacing above 0, which the builder never makes, is
    /// its lowest copy alone); spec: S-0109 claim 27 (C = 1 when pᵧ − ⌊h/2⌋ < 0) at the ends of
    /// the 32-bit range
    #[test]
    fn a_stack_without_spacing_is_one_copy() {
        for spacing in [0, -1, i32::MIN] {
            let s = Stack {
                spacing,
                base_row: 250,
            };
            assert_eq!(s.copies(0), 1, "spacing {spacing}");
        }
        let far = Stack {
            spacing: 1 << 20,
            base_row: i32::MAX,
        };
        // pᵧ − ⌊h/2⌋ = 2³² − 1, exactly.
        assert_eq!(far.copies(i32::MIN), 4095 + 2);
        let one = Stack {
            spacing: 1,
            base_row: i32::MAX,
        };
        // 2³² + 1 copies are more than a count holds: as many as it holds.
        assert_eq!(one.copies(i32::MIN), i32::MAX);
        let low = Stack {
            spacing: 10,
            base_row: i32::MIN,
        };
        assert_eq!(low.copies(i32::MAX), 1);
    }

    /// design: render (#127): the copies a view may show are found directly, and they are the
    /// copies whose bounds meet the view, of all the copies the view's top row gives the stack
    /// (spec: S-0109 claim 27; S-0101 F4b: the others draw no pixel), in their order
    #[test]
    fn the_copies_in_a_view_are_those_whose_bounds_meet_it() {
        let mut s = Scene::default();
        let heights = [1, 7, 16, 40];
        let images: Vec<u32> = heights
            .iter()
            .map(|&h| s.add_image(IndexedImage::new(9, h, vec![1; 9 * h as usize]).unwrap()))
            .collect();
        let size = (30, 20);
        let mut stacks = 0;
        for &image in &images {
            for spacing in [1, 5, 8, 11, 16, 40] {
                for (x, y, base_row) in [(0, 100, 100), (25, 90, 96), (-8, 3, 0), (40, -20, -20)] {
                    let item = Item {
                        image,
                        x,
                        y,
                        test: DepthTest::Writer,
                        depth: ItemDepth::Profile {
                            profile: Profile::Flat,
                            bias: 0,
                            companion: None,
                        },
                        paint: Paint::Row(0),
                        group: Group::Effects,
                        provisional: false,
                        object: None,
                        stack: Some(Stack { spacing, base_row }),
                    };
                    for oy in (-60..130).step_by(3) {
                        for ox in [-40, -12, -9, -8, 0, 10, 26, 40, 41] {
                            let range = s.copies_in(&item, (ox, oy), size);
                            let count = item.stack.unwrap().copies(oy);
                            let meeting: Vec<i32> = item
                                .copies(oy)
                                .enumerate()
                                .filter(|(_, c)| {
                                    let (l, t, r, b) = s.bounds(c);
                                    r > ox && b > oy && l < ox + 30 && t < oy + 20
                                })
                                .map(|(j, _)| j as i32)
                                .collect();
                            if count <= 1 {
                                assert_eq!(range, 0..count);
                                continue;
                            }
                            stacks += 1;
                            let found: Vec<i32> = range.clone().collect();
                            assert_eq!(found, meeting, "{item:?} at ({ox}, {oy})");
                            for j in range {
                                assert_eq!(item.copy(j), item.copies(oy).nth(j as usize).unwrap());
                            }
                        }
                    }
                }
            }
        }
        assert!(stacks > 1000, "{stacks} stacked views checked");
    }

    /// spec: S-0109 claim 27 (C = 1 when pᵧ − ⌊h/2⌋ < 0, else ⌊(pᵧ − ⌊h/2⌋) / h⌋ + 2, with pᵧ
    /// from the view's top row: the highest copy's unshifted centre lies strictly above that row;
    /// copies lowest first, h rows apart); S-0102 claim 13 and D40 (copy j's bias reduced by
    /// exactly j·h)
    #[test]
    fn stack_copies_follow_the_view_top() {
        let s = Stack {
            spacing: 10,
            base_row: 250,
        };
        assert_eq!(s.copies(0), 27);
        assert_eq!(s.copies(240), 3);
        assert_eq!(s.copies(241), 2);
        assert_eq!(s.copies(250), 2);
        assert_eq!(s.copies(251), 1);
        assert_eq!(s.copies(400), 1);
        let s11 = Stack {
            spacing: 11,
            base_row: 250,
        };
        assert_eq!(s11.copies(0), 24);
        for st in [s, s11] {
            for top in -40..300 {
                let c = st.copies(top);
                let centre = |j: i32| st.base_row - j * st.spacing;
                assert!(centre(c - 1) < top, "highest copy above the top row");
                if c > 1 {
                    assert!(centre(c - 2) >= top, "no copy too many");
                }
            }
        }
        let item = Item {
            image: 0,
            x: 3,
            y: 100,
            test: DepthTest::Reader,
            depth: ItemDepth::Profile {
                profile: Profile::Upright,
                bias: -50,
                companion: None,
            },
            paint: Paint::Shadow,
            group: Group::Buildings,
            provisional: false,
            object: None,
            stack: Some(s),
        };
        let copies: Vec<(i32, i32, i32)> = item
            .copies(240)
            .map(|c| match c.depth {
                ItemDepth::Profile { bias, .. } => (c.x, c.y, bias),
                ItemDepth::Tile { .. } => unreachable!(),
            })
            .collect();
        assert_eq!(copies, [(3, 100, -50), (3, 90, -60), (3, 80, -70)]);
        let single = Item {
            stack: None,
            ..item
        };
        assert_eq!(single.copies(-1000).count(), 1);
        // D40's marker: h = 12 gives copy 1 the bias −50 − 12 and copy 2 −50 − 24, not the
        // original's excessive −50 − 18 and −50 − 36 (S-0102 claim 13, a drawing-only departure).
        let d40 = Item {
            stack: Some(Stack {
                spacing: 12,
                base_row: 300,
            }),
            ..item
        };
        let biases: Vec<i32> = d40
            .copies(0)
            .take(3)
            .map(|c| match c.depth {
                ItemDepth::Profile { bias, .. } => bias,
                ItemDepth::Tile { .. } => unreachable!(),
            })
            .collect();
        assert_eq!(biases, [-50, -62, -74]);
    }

    /// spec: S-0109 claim 27 (the composite draws as many copies as the view's top row allows)
    #[test]
    fn compose_draws_the_stack_copies() {
        let mut s = Scene::default();
        let img = s.add_image(IndexedImage::new(1, 1, vec![1]).unwrap());
        let row = s.add_row([0xFFFF; 256]);
        s.items.push(Item {
            image: img,
            x: 0,
            y: 20,
            test: DepthTest::Ignore,
            depth: ItemDepth::Profile {
                profile: Profile::Upright,
                bias: 0,
                companion: None,
            },
            paint: Paint::Row(row),
            group: Group::Buildings,
            provisional: false,
            object: Some(1),
            stack: Some(Stack {
                spacing: 5,
                base_row: 20,
            }),
        });
        let painted = |top: i32| {
            let f = s.compose(
                &View {
                    origin: (0, top),
                    size: (1, 40),
                    reference: compose::DEPTH_REFERENCE,
                },
                &Filter::default(),
                &ComposeQuirks::default(),
            );
            (0..40)
                .filter(|&r| f.color[r as usize] == 0xFFFF)
                .map(|r| r + top)
                .collect::<Vec<i32>>()
        };
        // Top row 0: C = 20/5 + 2 = 6; the sixth copy (row −5) lies outside the view.
        assert_eq!(painted(0), [0, 5, 10, 15, 20]);
        assert_eq!(painted(-10), [-10, -5, 0, 5, 10, 15, 20]);
        // Top row 21: C = 1.
        assert_eq!(painted(21), Vec::<i32>::new());
        assert_eq!(painted(16), [20]);
        assert_eq!(pick(&s, 0, 10, 0), Some(1));
        assert_eq!(pick(&s, 0, 10, 16), None);
    }

    #[test]
    fn scaled_rgba_validation_logical_bounds_picking_and_release() {
        let mut s = Scene::default();
        let row = s.add_row([0xFFFF; 256]);
        // Validation rejects bad scale, non-divisible dims, or bad byte lengths without mutating.
        assert_eq!(s.add_rgba_scaled(4, 4, 0, vec![255; 64], None), None);
        assert_eq!(s.add_rgba_scaled(4, 4, 5, vec![255; 64], None), None);
        assert_eq!(s.add_rgba_scaled(3, 4, 2, vec![255; 48], None), None);
        assert_eq!(s.add_rgba_scaled(4, 3, 2, vec![255; 48], None), None);
        assert_eq!(s.add_rgba_scaled(4, 4, 2, vec![255; 60], None), None);
        assert!(s.images.is_empty());
        assert!(s.colours.is_empty());
        assert!(s.scales.is_empty());

        // 6 × 4 physical pixels at scale 2 => 3 × 2 logical pixels.
        // Centre texels for logical (ix, iy) are (2*ix + 1, 2*iy + 1).
        let mut rgba = vec![0u8; 6 * 4 * 4];
        // Fill logical (1, 1) centre texel (3, 3) with opaque red, others transparent.
        let at = (3 * 6 + 3) * 4;
        rgba[at..at + 4].copy_from_slice(&[248, 0, 0, 255]);
        let id = s.add_rgba_scaled(6, 4, 2, rgba, None).unwrap();
        assert_eq!(s.image_scale(id), 2);
        assert_eq!(s.logical_size(id), (3, 2));
        // Only primary ID is keyed in `colours`; companion ID is rejected for indexed writes.
        assert!(s.is_rgba(id));
        assert!(!s.is_rgba(id + 1));
        assert!(!s.replace_image(id, IndexedImage::new(6, 4, vec![1; 24]).unwrap()));
        assert!(!s.resize_image(id + 1, IndexedImage::new(1, 1, vec![1]).unwrap()));

        let it = Item {
            image: id,
            x: 10,
            y: 20,
            test: DepthTest::Writer,
            depth: ItemDepth::Profile {
                profile: Profile::Upright,
                bias: 0,
                companion: None,
            },
            paint: Paint::Row(row),
            group: Group::Vehicles,
            provisional: false,
            object: Some(7),
            stack: None,
        };
        assert_eq!(s.bounds(&it), (10, 20, 13, 22));
        s.items.push(it);
        let view = View {
            origin: (10, 20),
            size: (4, 4),
            reference: compose::DEPTH_REFERENCE,
        };
        let frame = s.compose(&view, &Filter::default(), &ComposeQuirks::default());
        assert_eq!(frame.color[5], 0xF800);
        assert_eq!(frame.color[0], 0);
        // Upright depth anchored on logical r1 = 21 (view row 1), not physical r1 = 23.
        let expected_depth = compose::quantise_depth(frame.row_depth(1)) as u16;
        assert_eq!(frame.depth[5], expected_depth);
        assert_eq!(
            s.object_at(11, 21, &view, &Filter::default(), &ComposeQuirks::default()),
            Some(7)
        );
        assert_eq!(
            s.object_at(10, 20, &view, &Filter::default(), &ComposeQuirks::default()),
            None
        );

        // Shadow paint on a scaled RGBA coverage image still works without rgb_indices.
        let mut shadow_scene = Scene::default();
        let bg = shadow_scene.add_image(IndexedImage::new(4, 4, vec![1; 16]).unwrap());
        let bg_row = shadow_scene.add_row([0xFFFF; 256]);
        let mut s_rgba = vec![0u8; 6 * 4 * 4];
        s_rgba[at..at + 4].copy_from_slice(&[0, 0, 0, 255]);
        let sid = shadow_scene.add_rgba_scaled(6, 4, 2, s_rgba, None).unwrap();
        shadow_scene.items.push(Item {
            image: bg,
            x: 0,
            y: 0,
            test: DepthTest::Ignore,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: None,
            },
            paint: Paint::Row(bg_row),
            group: Group::Tiles,
            provisional: false,
            object: None,
            stack: None,
        });
        shadow_scene.items.push(Item {
            image: sid,
            x: 0,
            y: 0,
            test: DepthTest::Ignore,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: None,
            },
            paint: Paint::Shadow,
            group: Group::Shadows,
            provisional: false,
            object: None,
            stack: None,
        });
        let sf = shadow_scene.compose(
            &View {
                origin: (0, 0),
                size: (4, 4),
                reference: compose::DEPTH_REFERENCE,
            },
            &Filter::default(),
            &ComposeQuirks::default(),
        );
        assert_eq!(sf.color[5], compose::darken565(0xFFFF));
        assert_eq!(sf.color[0], 0xFFFF);

        // 0×0 release reserves pair, resets scale & partial flag, and bumps generation.
        let gen_before = s.image_generation(id);
        assert_eq!(
            s.put_rgba_scaled(Some(id), 0, 0, 2, Vec::new(), None),
            Some(id)
        );
        assert!(s.is_rgba(id));
        assert_eq!(s.colours.get(&id), Some(&false));
        assert_eq!(s.image_scale(id), 1);
        assert_eq!(s.logical_size(id), (0, 0));
        assert!(s.image_generation(id) > gen_before);
    }

    #[test]
    fn scaled_indexed_validation_resize_and_cpu_compose() {
        let mut s = Scene::default();
        let mut row_px = [0u16; 256];
        row_px[5] = 0x07E0;
        let row = s.add_row(row_px);

        // Reject invalid scales and non-divisible dimensions without mutation.
        assert_eq!(
            s.add_image_scaled(IndexedImage::new(4, 4, vec![5; 16]).unwrap(), 0),
            None
        );
        assert_eq!(
            s.add_image_scaled(IndexedImage::new(4, 4, vec![5; 16]).unwrap(), 5),
            None
        );
        assert_eq!(
            s.add_image_scaled(IndexedImage::new(3, 4, vec![5; 12]).unwrap(), 2),
            None
        );
        assert!(s.images.is_empty());

        // 4 × 4 physical at 2× => 2 × 2 logical; centre texel of (1, 0) is (3, 1).
        let mut px = vec![0u8; 16];
        px[4 + 3] = 5;
        let id = s
            .add_image_scaled(IndexedImage::new(4, 4, px).unwrap(), 2)
            .unwrap();
        assert_eq!(s.image_scale(id), 2);
        assert_eq!(s.logical_size(id), (2, 2));
        assert!(!s.is_rgba(id));

        s.items.push(Item {
            image: id,
            x: 1,
            y: 1,
            test: DepthTest::Writer,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: None,
            },
            paint: Paint::Row(row),
            group: Group::Vehicles,
            provisional: false,
            object: Some(9),
            stack: None,
        });
        let view = View {
            origin: (0, 0),
            size: (4, 4),
            reference: compose::DEPTH_REFERENCE,
        };
        let frame = s.compose(&view, &Filter::default(), &ComposeQuirks::default());
        assert_eq!(frame.color[4 + 2], 0x07E0);
        assert_eq!(frame.color[4 + 1], 0);
        assert_eq!(
            s.object_at(2, 1, &view, &Filter::default(), &ComposeQuirks::default()),
            Some(9)
        );

        // Resize in place from 2× to 1× and then release to 0×0.
        assert!(!s.resize_image_scaled(id, IndexedImage::new(3, 2, vec![5; 6]).unwrap(), 2));
        assert_eq!(s.image_scale(id), 2);
        assert!(s.resize_image_scaled(id, IndexedImage::new(2, 2, vec![5; 4]).unwrap(), 1));
        assert_eq!(s.image_scale(id), 1);
        assert_eq!(s.logical_size(id), (2, 2));
        assert!(s.resize_image_scaled(id, IndexedImage::empty(), 2));
        assert_eq!(s.image_scale(id), 1);
        assert_eq!(s.logical_size(id), (0, 0));
    }

    #[test]
    fn clear_image_slot_preserving_rgba_tag_and_put_rgba_scaled_owned_inplace_swap() {
        let mut s = Scene::default();
        // 4×4 @ 2× HD RGBA image: N = 16 pixels -> 5N = 80 bytes total.
        let hd_rgba: Vec<u8> = (0..16u8)
            .flat_map(|i| [i * 10, i * 5, i * 3, 200 + (i % 50)])
            .collect();
        let hd_idx: Vec<u8> = (0..16u8).map(|i| if i % 2 == 0 { 0 } else { 17 }).collect();
        let id = s
            .put_rgba_scaled_owned(None, 4, 4, 2, hd_rgba, Some(hd_idx))
            .expect("owned 2x rgba upload");
        assert!(s.is_rgba(id));
        assert_eq!(s.image_scale(id), 2);
        assert_eq!(s.image_gen(id), s.image_generation(id));
        // Verify alpha was swapped into coverage plane and team index into rgba[3].
        assert_eq!(s.images[id as usize].pixels().len(), 16);
        assert_eq!(s.images[id as usize + 1].pixels().len(), 64);
        assert_eq!(s.images[id as usize].get(0, 0), Some(200));
        assert_eq!(s.images[id as usize].get(1, 0), Some(201));
        let rgb_idx = s.rgb_indices(id).unwrap();
        assert_eq!(rgb_idx[0], [0, 0, 0, 0]);
        assert_eq!(rgb_idx[1], [10, 5, 3, 17]);

        // Clear slot first: frees exact 5N = 80 bytes while preserving RGBA tag.
        let gen_before = s.image_gen(id);
        let freed = s.clear_image_slot_preserving_rgba_tag(id);
        assert_eq!(freed, 80);
        assert!(
            s.is_rgba(id),
            "RGBA tag must stay preserved for in-place reuse"
        );
        assert_eq!(s.colours.get(&id), Some(&false));
        assert_eq!(s.image_scale(id), 1);
        assert_eq!(s.logical_size(id), (0, 0));
        assert!(s.image_gen(id) > gen_before);
        // Clearing again frees 0 bytes.
        assert_eq!(s.clear_image_slot_preserving_rgba_tag(id), 0);

        // Reuse the cleared slot in place at 1× (2×2 = 4 px -> 20 bytes total) via owned swap.
        let lo_rgba = vec![
            10, 20, 30, 128, 40, 50, 60, 255, 70, 80, 90, 0, 100, 110, 120, 64,
        ];
        let lo_idx = vec![5, 0, 9, 12];
        let reused = s
            .put_rgba_scaled_owned(Some(id), 2, 2, 1, lo_rgba, Some(lo_idx))
            .expect("in-place reuse after clear");
        assert_eq!(reused, id);
        assert_eq!(s.colours.get(&id), Some(&true), "partial alpha tracked");
        assert_eq!(s.images[id as usize].pixels(), &[128, 255, 0, 64]);
        assert_eq!(
            s.rgb_indices(id).unwrap(),
            &[
                [10, 20, 30, 5],
                [40, 50, 60, 0],
                [70, 80, 90, 9],
                [100, 110, 120, 12],
            ]
        );
    }

    #[test]
    fn compose_lit_forwards_scene_biome_fog() {
        let mut s = Scene {
            biome_fog: [30, 60, 120, 200],
            ..Scene::default()
        };
        let img = s.add_image(IndexedImage::new(1, 1, vec![1]).unwrap());
        let row = s.add_row([compose::pack565(Rgb8::new(200, 200, 200)); 256]);
        let shade = compose::Shade::new(row, 1, 1000).with_tint(compose::StatusTint {
            rgb: [128, 128, 128],
            mode: compose::TintMode::TerrainGrade,
            intensity: 0,
        });
        s.items.push(Item {
            image: img,
            x: 0,
            y: 0,
            test: DepthTest::Ignore,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: None,
            },
            paint: Paint::Lit(shade),
            group: Group::Tiles,
            provisional: false,
            object: None,
            stack: None,
        });
        let view = View {
            origin: (0, 0),
            size: (1, 1),
            reference: compose::DEPTH_REFERENCE,
        };
        let f_dim = s.compose_lit(
            &view,
            &Filter::default(),
            &ComposeQuirks::default(),
            Some(vec![64]),
        );
        assert_eq!(f_dim.biome_fog, s.biome_fog);
        let f_lit = s.compose_lit(
            &view,
            &Filter::default(),
            &ComposeQuirks::default(),
            Some(vec![127]),
        );
        assert_ne!(
            f_dim.color[0], f_lit.color[0],
            "biome_fog must tint dim terrain"
        );
    }
}
