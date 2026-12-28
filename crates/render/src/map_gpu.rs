//! The map scene on the GPU (WebGL2 core path, PLAN.md 4.1).
//!
//! Scene images go into an `R8Uint` array texture atlas, palette rows into an
//! `Rgba8Unorm` texture, and each visible item is one instance. Depth uses a
//! `Depth32Float` buffer holding depth / 65536, which is exact for every
//! depth value 0 … 65535 of S-0102; the depth tests are the hardware tests
//! (≤ for tiles, < for everything else, claims 9 and 10), and writers are
//! the pipelines that store depth. Items are drawn in scene order, batched
//! into runs that share a pipeline, so the result matches
//! [`Scene::compose`] pixel for pixel. The one exception is shadows: the GPU
//! halves the expanded 8-bit channels by blending, rounded down (a shadow's
//! source alpha `SHADOW_FACTOR` in the shader, the opaque pipelines blending
//! source + target × source alpha so bodies and their shadows share a
//! pipeline and a draw), so a shadowed pixel packs to the CPU's 5-6-5
//! halving and a later translucent drawing reads the same backdrop, but its
//! low display bits can differ from the CPU's re-expanded channels (S-0102
//! claim 26, F7: an engine that keeps 8-bit channels packs to the same
//! hi-colour pixel; the display path here keeps the expanded channels).

use std::sync::Arc;

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::compose::{ComposeQuirks, DepthTest, Paint, Profile, expand565};
use crate::scene::{Filter, ItemDepth, Scene, View};
use crate::spots::{Spot, SpotGroup, SpotKind};

/// WGSL source.
pub const SHADER_SOURCE: &str = include_str!("map_gpu.wgsl");

/// Depth format of the map pass.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Colour format of the map pass target.
pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const NO_IMAGE: u32 = u32::MAX;

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct ViewUniform {
    origin: [i32; 2],
    size: [i32; 2],
    reference: i32,
    rows_per_column: i32,
    /// The number of palette rows the scene has (#151).
    rows: i32,
    /// The magnetic wave's view-edge margin ([`crate::spots::WAVE_MARGIN`]):
    /// the shader leaves a wave pixel within it undrawn (design: render
    /// (#117)).
    wave_margin: i32,
}

/// A spot's instance in the spot buffer (design: render (#117)): 24 bytes
/// instead of an [`Instance`]'s 80, in world pixels, so that it holds for
/// every view.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
struct SpotInstance {
    /// World x, world y, depth bias, and the kind in bits 0 to 7 with the
    /// offset's x and y as signed bytes in bits 8 to 15 and 16 to 23.
    place: [i32; 4],
    /// The colour, and the blended weights or the wave's *k*.
    paint: [u32; 2],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, Pod, Zeroable)]
struct Instance {
    image: [u32; 4],
    place: [i32; 4],
    depth: [u32; 4],
    paint: [u32; 4],
    /// The companion depth image's world x and y, width and height.
    companion: [i32; 4],
}

/// Where an image sits in the atlas.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Slot {
    x: u32,
    y: u32,
    layer: u32,
}

impl Slot {
    /// No place in the atlas: the image is wider or taller than a layer and
    /// its items are not drawn (design: render (#108)).
    const ABSENT: Slot = Slot {
        x: 0,
        y: 0,
        layer: NO_IMAGE,
    };

    /// Whether the image has a place in the atlas.
    fn present(self) -> bool {
        self.layer != NO_IMAGE
    }
}

/// The height of the shelves that take an image `h` rows tall, in layers
/// of `side` rows: 8, 12, 16, 24, 32, 48 and so on, so a shelf is at most
/// half again as tall as an image it takes (design: render (#105)).
fn shelf_class(h: u32, side: u32) -> u32 {
    let mut c = 8u32;
    loop {
        if h <= c {
            return c.min(side);
        }
        if h <= c + c / 2 {
            return (c + c / 2).min(side);
        }
        c *= 2;
    }
}

/// Puts span `(x, w)` back into the sorted, disjoint `spans`, merged with
/// its neighbours.
fn insert_span(spans: &mut Vec<(u32, u32)>, (x, w): (u32, u32)) {
    let i = spans.partition_point(|&(sx, _)| sx < x);
    spans.insert(i, (x, w));
    if i + 1 < spans.len() && spans[i].0 + spans[i].1 == spans[i + 1].0 {
        spans[i].1 += spans[i + 1].1;
        spans.remove(i + 1);
    }
    if i > 0 && spans[i - 1].0 + spans[i - 1].1 == spans[i].0 {
        spans[i - 1].1 += spans[i].1;
        spans.remove(i);
    }
}

/// One shelf: its height class and its free column spans `(x, w)`, sorted.
#[derive(Clone, Debug)]
struct Shelf {
    height: u32,
    free: Vec<(u32, u32)>,
}

/// The atlas's allocator over layers of `side × side` (design: render
/// (#105)): shelves of height classes, first fit over the layers, each
/// shelf with free spans that are merged when an image leaves, and an
/// emptied shelf gives its rows back to its layer.
#[derive(Clone, Debug)]
struct Shelves {
    side: u32,
    /// The free row spans `(y, h)` of each layer, sorted.
    gaps: Vec<Vec<(u32, u32)>>,
    /// The shelves by layer and top row.
    shelves: std::collections::BTreeMap<(u32, u32), Shelf>,
    /// The shelves with a free span, by height class.
    open: std::collections::BTreeMap<u32, std::collections::BTreeSet<(u32, u32)>>,
}

impl Shelves {
    fn new(side: u32, layers: u32) -> Self {
        let mut s = Self {
            side,
            gaps: Vec::new(),
            shelves: Default::default(),
            open: Default::default(),
        };
        s.set_layers(layers);
        s
    }

    /// Places into `layers` layers: more, or fewer when those left out hold
    /// no shelf.
    fn set_layers(&mut self, layers: u32) {
        let keep = layers.max(self.used_layers()) as usize;
        self.gaps.truncate(keep);
        while self.gaps.len() < keep {
            self.gaps.push(vec![(0, self.side)]);
        }
    }

    /// One past the last layer holding a shelf.
    fn used_layers(&self) -> u32 {
        self.shelves.keys().next_back().map_or(0, |&(l, _)| l + 1)
    }

    /// Atlas pixels in shelves.
    fn committed(&self) -> u64 {
        self.shelves
            .values()
            .map(|s| u64::from(s.height) * u64::from(self.side))
            .sum()
    }

    /// A place for a `w` × `h` image, `None` when there is none (or the
    /// image is empty or larger than a layer).
    fn place(&mut self, w: u32, h: u32) -> Option<Slot> {
        let side = self.side;
        if w == 0 || h == 0 || too_large(w, h, side) {
            return None;
        }
        let class = shelf_class(h, side);
        let mut found = None;
        if let Some(set) = self.open.get(&class) {
            for &at in set {
                let shelf = &self.shelves[&at];
                if let Some(i) = shelf.free.iter().position(|&(_, fw)| fw >= w) {
                    found = Some((at, i));
                    break;
                }
            }
        }
        if let Some((at, i)) = found {
            let shelf = self.shelves.get_mut(&at).expect("an open shelf");
            let (x, fw) = shelf.free[i];
            if fw == w {
                shelf.free.remove(i);
            } else {
                shelf.free[i] = (x + w, fw - w);
            }
            if shelf.free.is_empty()
                && let Some(set) = self.open.get_mut(&class)
            {
                set.remove(&at);
            }
            return Some(Slot {
                x,
                y: at.1,
                layer: at.0,
            });
        }
        let (layer, i) = self.gaps.iter().enumerate().find_map(|(layer, gaps)| {
            gaps.iter()
                .position(|&(_, gh)| gh >= class)
                .map(|i| (layer, i))
        })?;
        let gaps = &mut self.gaps[layer];
        let (y, gh) = gaps[i];
        if gh == class {
            gaps.remove(i);
        } else {
            gaps[i] = (y + class, gh - class);
        }
        let at = (layer as u32, y);
        let free = if w < side {
            vec![(w, side - w)]
        } else {
            Vec::new()
        };
        if !free.is_empty() {
            self.open.entry(class).or_default().insert(at);
        }
        self.shelves.insert(
            at,
            Shelf {
                height: class,
                free,
            },
        );
        Some(Slot {
            x: 0,
            y,
            layer: layer as u32,
        })
    }

    /// Gives back the place of a `w` wide image at `slot`.
    fn free(&mut self, slot: Slot, w: u32) {
        let at = (slot.layer, slot.y);
        let side = self.side;
        let Some(shelf) = self.shelves.get_mut(&at) else {
            return;
        };
        insert_span(&mut shelf.free, (slot.x, w));
        let class = shelf.height;
        if shelf.free == [(0, side)] {
            self.shelves.remove(&at);
            if let Some(set) = self.open.get_mut(&class) {
                set.remove(&at);
            }
            if let Some(gaps) = self.gaps.get_mut(slot.layer as usize) {
                insert_span(gaps, (slot.y, class));
            }
        } else {
            self.open.entry(class).or_default().insert(at);
        }
    }
}

/// Packs rectangles into layers of `side × side`, tallest first, into
/// shelves of at most `max_layers` layers. Returns the slots and the
/// allocator, which places later rectangles around them. An empty
/// rectangle, or one wider or taller than a layer, gets [`Slot::ABSENT`]
/// (design: render (#108)); so does one that finds no place.
fn pack(sizes: &[(u32, u32)], side: u32, max_layers: u32) -> (Vec<Slot>, Shelves) {
    let mut order: Vec<usize> = (0..sizes.len()).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(sizes[i].1));
    let mut slots = vec![Slot::ABSENT; sizes.len()];
    let mut shelves = Shelves::new(side, max_layers);
    for i in order {
        let (w, h) = sizes[i];
        // design: render (#108): an image larger than a layer is left out, not the whole upload
        slots[i] = shelves.place(w, h).unwrap_or(Slot::ABSENT);
    }
    (slots, shelves)
}

/// Whether a `w` × `h` image is wider or taller than a layer of `side`;
/// such an image gets [`Slot::ABSENT`] (design: render (#108)).
fn too_large(w: u32, h: u32, side: u32) -> bool {
    w > side || h > side
}

/// The layers an atlas of `layers` grows to, at most `max`: half again,
/// at least two more (design: render (#105)).
fn grown_layers(layers: u32, max: u32) -> u32 {
    layers.saturating_add((layers / 2).max(2)).min(max)
}

/// Warns about the images of `placed` (size and slot) that got no slot in
/// an atlas of `side`: their items are not drawn on the GPU.
fn warn_absent(placed: impl IntoIterator<Item = ((u32, u32), Slot)>, side: u32) {
    for ((w, h), slot) in placed {
        if !slot.present() {
            log::warn!(
                "a {w} × {h} image exceeds the GPU atlas of {side} × {side}: its items are not drawn"
            );
        }
    }
}

/// Atlas layers kept free at upload for images added later
/// ([`MapRenderer::sync`]); our own choice.
const SPARE_LAYERS: u32 = 1;

/// The side of an atlas layer when the device allows it; our own choice.
const ATLAS_SIDE: u32 = 4096;

/// The largest side of the palette-row texture on `device`: the atlas's
/// default side, whatever side a test gives the atlas.
fn row_side(device: &wgpu::Device) -> u32 {
    device.limits().max_texture_dimension_2d.min(ATLAS_SIDE)
}

/// Pipelines by role.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Tile = 0,
    /// Writer, reader and a drawing that ignores depth (neither reads nor
    /// writes it, S-0102 claim 25): opaque drawings and shadows alike, a
    /// shadow darkening what is under it by the blend (design: render
    /// (#114)); a shadow that stores its depth where it darkens (S-0102
    /// claim 27) is a writer.
    Writer = 1,
    Reader = 2,
    Ignore = 3,
    /// Shadows with a tile's depth test (S-0102 claim 9: drawn where depth
    /// ≤ stored), blended as a writer's: one that stores its depth where it
    /// darkens (claim 27) and one that does not (design: render (#531)).
    TileShadow = 4,
    TileShadowReader = 5,
    /// Translucent drawings (S-0102 claim 32, F8) with the depth tests of
    /// a tile, a writer, a reader and a drawing that ignores depth: the
    /// shader blends with a copy of the target.
    BlendTile = 6,
    BlendWriter = 7,
    BlendReader = 8,
    BlendIgnore = 9,
    /// Single-pixel drawings ([`crate::spots`]): depth readers that compute
    /// their pixel from the copy of the target.
    Spot = 10,
    /// Single-pixel drawings with no depth test: the strike line's end
    /// marker (S-0519 claim 27).
    SpotIgnore = 11,
}

/// Every role, in pipeline order.
const ROLES: [Role; 12] = [
    Role::Tile,
    Role::Writer,
    Role::Reader,
    Role::Ignore,
    Role::TileShadow,
    Role::TileShadowReader,
    Role::BlendTile,
    Role::BlendWriter,
    Role::BlendReader,
    Role::BlendIgnore,
    Role::Spot,
    Role::SpotIgnore,
];

impl Role {
    /// The role of a drawing with `paint` and depth test `test`, as the CPU
    /// reference draws it (`compose::Frame::draw`) whatever its depth
    /// source: a tile without depth data (`depth: None`) takes the role of
    /// a drawing with no depth test (S-0102 claim 9).
    ///
    /// design: render (#531): one choice for tile and profile depth alike.
    fn of(paint: Paint, test: DepthTest, q: &ComposeQuirks) -> Self {
        match (paint, test) {
            // spec: S-0102 claim 27 (a cell-pass shadow stores its depth, quirks.cell_pass_shadows_write_depth)
            (Paint::Shadow, DepthTest::Writer) if q.cell_pass_shadows_write_depth => Role::Writer,
            (Paint::Shadow, DepthTest::Tile) if q.cell_pass_shadows_write_depth => Role::TileShadow,
            // spec: S-0102 claim 9 (a tile's test, depth ≤ stored), claim 27 (switch off: the shadow stores no depth)
            (Paint::Shadow, DepthTest::Tile) => Role::TileShadowReader,
            // spec: S-0102 claim 25 (no depth test: drawn whatever the stored depth), S-0111 claim 16 (the self-heal marker)
            (Paint::Shadow, DepthTest::Ignore) => Role::Ignore,
            // A shadow otherwise reads depth and stores none.
            (Paint::Shadow, _) => Role::Reader,
            (Paint::Translucent(..), DepthTest::Reader) => Role::BlendReader,
            (Paint::Translucent(..), DepthTest::Tile) => Role::BlendTile,
            (Paint::Translucent(..), DepthTest::Writer) => Role::BlendWriter,
            (Paint::Translucent(..), DepthTest::Ignore) => Role::BlendIgnore,
            (_, DepthTest::Reader) => Role::Reader,
            (_, DepthTest::Tile) => Role::Tile,
            (_, DepthTest::Writer) => Role::Writer,
            (_, DepthTest::Ignore) => Role::Ignore,
        }
    }

    /// The role's pipeline.
    #[inline]
    fn index(self) -> usize {
        self as usize
    }

    /// Whether the role draws spots from the spot buffer.
    fn spot(self) -> bool {
        matches!(self, Role::Spot | Role::SpotIgnore)
    }

    /// Whether the role blends with the target's earlier pixels in the
    /// shader, so that it needs a copy of them.
    fn translucent(self) -> bool {
        matches!(
            self,
            Role::BlendTile
                | Role::BlendWriter
                | Role::BlendReader
                | Role::BlendIgnore
                | Role::Spot
                | Role::SpotIgnore
        )
    }
}

/// What the map pass drew and uploaded: the counters of the performance
/// benchmark (M8 step C4). [`MapRenderer::take_stats`] returns them and
/// starts counting again.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MapStats {
    /// Logical scene items accumulated since the last stats read. Each
    /// render counts nearby cell-pass items (including a reused prefix)
    /// and object-pass items, with stack copies counted individually
    /// (design: render (#113)).
    pub items: usize,
    /// Instances drawn (each a six-vertex quad).
    pub instances: usize,
    /// Draw calls.
    pub draws: usize,
    /// Render passes begun.
    pub passes: usize,
    /// Copies of the target into the backdrop before translucent runs (after
    /// bounded per-pass copy coalescing).
    pub copies: usize,
    /// Pixels those copies moved.
    pub copied_px: u64,
    /// Texture and buffer writes.
    pub uploads: usize,
    /// Bytes those writes moved.
    pub upload_bytes: u64,
    /// The light-alpha writes among `uploads` (design: render (#119)).
    pub light_uploads: usize,
}

/// How full the atlas and the palette-row texture are: the benchmark's
/// gauges (#105, #107), read with [`MapRenderer::atlas_use`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AtlasUse {
    /// The side of an atlas layer.
    pub side: u32,
    /// Atlas layers.
    pub layers: u32,
    /// Atlas pixels given to images so far: whole shelves, from the top of
    /// each layer down to the lowest shelf opened.
    pub committed_px: u64,
    /// Palette rows uploaded.
    pub rows: usize,
}

/// GPU resources for one scene.
pub struct MapRenderer {
    pipelines: [wgpu::RenderPipeline; ROLES.len()],
    bind_group: wgpu::BindGroup,
    layout: wgpu::BindGroupLayout,
    view_buffer: wgpu::Buffer,
    instances: wgpu::Buffer,
    instance_capacity: usize,
    /// The spot instances of [`Self::spot_layout`] (design: render (#117)).
    spot_buffer: wgpu::Buffer,
    spot_capacity: usize,
    slots: Vec<Slot>,
    /// The size of each image of [`Scene::images`] as it was placed: a
    /// rewrite at another size moves it (design: render (#105)).
    sizes: Vec<(u32, u32)>,
    /// Atlas slots of [`Scene::signed`].
    signed_slots: Vec<Slot>,
    rows_per_column: u32,
    atlas: wgpu::Texture,
    atlas_layers: u32,
    /// Whether atlas growth can copy layers on the GPU (`Vulkan`, `Metal`,
    /// `Dx12`, `BrowserWebGpu`); GL/WebGL2 backends re-upload from the scene
    /// instead.
    gpu_atlas_copy: bool,
    /// The device's limit on the atlas's layers.
    max_layers: u32,
    shelves: Shelves,
    row_count: usize,
    /// The scene's [`Scene::rewrites`] when last uploaded or synced.
    rewrites_seen: u64,
    /// The scene's [`Scene::row_rewrites`] when last uploaded or synced
    /// (design: render (#107)).
    row_rewrites_seen: u64,
    rows: wgpu::Texture,
    /// The light-alpha texture and its size.
    alpha: (wgpu::Texture, (u32, u32)),
    /// Whether the light-alpha texture holds 127 everywhere.
    alpha_default: bool,
    /// The most recent untagged light-alpha values, if held for a byte
    /// comparison. Tagged writes avoid keeping a second view-sized copy.
    alpha_held: Vec<u8>,
    /// The caller's tag of the texture ([`Self::render_lit_tagged`]):
    /// values given again under the same tag are not compared (#119).
    alpha_tag: Option<u64>,
    /// Reusable tightly packed scratch buffer for sub-rectangle light-alpha
    /// uploads ([`Self::set_alpha_rects`]).
    alpha_scratch: Vec<u8>,
    /// The copy of the target's pixels that a translucent drawing blends
    /// with (S-0102 claim 32), of the light-alpha texture's size.
    backdrop: wgpu::Texture,
    /// The counters since the last [`MapRenderer::take_stats`].
    stats: MapStats,
    /// The last frame's instance list, as the instance buffer holds it, and
    /// their view rectangles, kept for their room.
    list: Vec<Instance>,
    rects: Vec<[u32; 4]>,
    /// The list before the last, kept for its room.
    spare: Vec<Instance>,
    /// Whether the instance buffer holds `list` (false for a new buffer).
    list_held: bool,
    /// Invalidates [`Self::cell_prefix`] when a cell-pass primary image,
    /// tile depth image or signed companion gains or changes its atlas slot,
    /// including when a missing reference is filled. Object-only slot
    /// changes leave the cached prefix valid.
    atlas_slot_rev: u64,
    /// Monotonic identifier assigned to each newly built [`CellCull`].
    next_cull_id: u64,
    /// The cell pass's items by place, kept while the cell pass stays
    /// (design: render (#113)).
    cull: Option<CellCull>,
    /// Cached built cell-pass instance prefix, reused on stationary frames
    /// when only object-pass items change.
    cell_prefix: Option<CellPrefix>,
    /// Cumulative number of frames that reused [`Self::cell_prefix`].
    cell_prefix_hits: u64,
    /// Images rewritten at another size since the last render.
    resized: Vec<u32>,
    /// A frame's cell-pass items near the view, kept for its room.
    near: Vec<u32>,
    /// The scene's spot groups laid out in world pixels, as the spot buffer
    /// holds them, kept while their spots stay (design: render (#117)).
    spot_layout: Option<SpotLayout>,
}

/// Inputs that uniquely determine the built cell-pass instance prefix.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct CellPrefixKey {
    cull_id: u64,
    cell_pass_rev: u64,
    cell_pass_paint_rev: u64,
    cell_pass_len: usize,
    atlas_slot_rev: u64,
    origin: (i32, i32),
    size: (u32, u32),
    filter_mask: u16,
    filter_provisional: bool,
    cell_pass_shadows_write_depth: bool,
    rows_len: usize,
}

/// Cached cell-pass prefix held at `self.list[..instances]` and
/// `self.rects[..instances]`.
struct CellPrefix {
    key: CellPrefixKey,
    instances: usize,
    items: usize,
    batches: Vec<Batch>,
    /// Snapshot of each near cell-pass item's attributes when the prefix was
    /// built, verified in debug builds to catch unrevisioned mutations.
    #[cfg(debug_assertions)]
    near_attrs: Vec<(u32, Paint, DepthTest, ItemDepth, crate::scene::Group, bool)>,
}

/// The side of a [`CellCull`] bucket in world pixels (design: render
/// (#113): about a cell's width, so that the buckets a view meets hold few
/// items outside it; a 1920 × 1080 view meets about 560).
const CULL_BUCKET: i32 = 64; // design: render (#113)

/// The most buckets an item is filed in; a larger item is looked at in
/// every frame (design: render (#113)).
const CULL_SPAN: i64 = 256; // design: render (#113)

/// The items of a cell pass filed by the world buckets their rectangles
/// meet (design: render (#113)), so that a frame looks only at those near
/// its view. It holds while the scene's [`Scene::cell_pass_rev`] and
/// [`Scene::cell_pass_len`] are those it was made for and none of the
/// images its items draw changed size.
struct CellCull {
    id: u64,
    rev: u64,
    len: usize,
    /// [`Scene::cell_pass_paint_rev`] when `images`/`signed` reference sets
    /// were last scanned.
    refs_paint_rev: u64,
    /// Whether the cell pass references image `i` (primary `item.image` or
    /// tile depth image `ItemDepth::Tile { depth: Some(i), .. }`).
    images: Vec<bool>,
    /// Cell-pass image indices that were out of bounds of `images` when scanned.
    missing_images: std::collections::BTreeSet<u32>,
    /// Whether the cell pass references signed companion image `i`.
    signed: Vec<bool>,
    /// Cell-pass signed companion indices that were out of bounds of `signed`
    /// when scanned.
    missing_signed: std::collections::BTreeSet<u32>,
    /// The bucket of the grid's first column and row.
    origin: (i32, i32),
    /// The grid's columns and rows.
    dims: (i32, i32),
    /// Each bucket's items, in scene order, row by row.
    buckets: Vec<Vec<u32>>,
    /// Items looked at in every frame: a stack (its copies depend on the
    /// view) or an item larger than [`CULL_SPAN`] buckets.
    always: Vec<u32>,
    /// Last clamped bucket range `(x0, y0, x1, y1)` written into the caller's
    /// `near` buffer; repeated queries for the same bucket range reuse it.
    near_key: Option<(i32, i32, i32, i32)>,
    /// Per-item generation table for O(1) deduplication before sorting.
    seen: Vec<u32>,
    /// Current deduplication stamp.
    stamp: u32,
}

impl CellCull {
    fn record_ref(table: &mut [bool], missing: &mut std::collections::BTreeSet<u32>, id: u32) {
        if let Some(slot) = table.get_mut(id as usize) {
            *slot = true;
        } else {
            missing.insert(id);
        }
    }

    /// Files the cell pass of `scene`, reusing the previous bucket storage.
    fn new(scene: &Scene, id: u64, previous: Option<Self>) -> Self {
        let len = scene.cell_pass_len.min(scene.items.len());
        let mut images = vec![false; scene.images.len()];
        let mut missing_images = std::collections::BTreeSet::new();
        let mut signed = vec![false; scene.signed.len()];
        let mut missing_signed = std::collections::BTreeSet::new();
        let mut always = Vec::new();
        let mut filed = Vec::with_capacity(len);
        let (mut lo, mut hi) = ((i32::MAX, i32::MAX), (i32::MIN, i32::MIN));
        for (n, item) in scene.items[..len].iter().enumerate() {
            match item.depth {
                ItemDepth::Tile { depth: Some(d), .. } => {
                    Self::record_ref(&mut images, &mut missing_images, d);
                }
                ItemDepth::Profile {
                    companion: Some((ci, ..)),
                    ..
                } => {
                    Self::record_ref(&mut signed, &mut missing_signed, ci);
                }
                _ => {}
            }
            let Some(seen) = images.get_mut(item.image as usize) else {
                missing_images.insert(item.image);
                always.push(n as u32);
                continue;
            };
            *seen = true;
            let (l, t, r, b) = scene.bounds(item);
            if r <= l || b <= t {
                // Draws no pixel anywhere; looked at so that its count stays.
                always.push(n as u32);
                continue;
            }
            let span = (
                l.div_euclid(CULL_BUCKET),
                t.div_euclid(CULL_BUCKET),
                (r - 1).div_euclid(CULL_BUCKET),
                (b - 1).div_euclid(CULL_BUCKET),
            );
            let count = (i64::from(span.2) - i64::from(span.0) + 1)
                * (i64::from(span.3) - i64::from(span.1) + 1);
            if item.stack.is_some() || count > CULL_SPAN {
                always.push(n as u32);
                continue;
            }
            lo = (lo.0.min(span.0), lo.1.min(span.1));
            hi = (hi.0.max(span.2), hi.1.max(span.3));
            filed.push((n as u32, span));
        }
        let dims = if filed.is_empty() {
            (0, 0)
        } else {
            (hi.0 - lo.0 + 1, hi.1 - lo.1 + 1)
        };
        // A map edit typically changes just a few cells. Keep the space
        // in each bucket when rebuilding the same grid, never its indices.
        let mut buckets = if let Some(mut old) = previous.filter(|old| old.dims == dims) {
            for bucket in &mut old.buckets {
                bucket.clear();
            }
            old.buckets
        } else {
            vec![Vec::new(); (dims.0 as usize) * (dims.1 as usize)]
        };
        for (n, (x0, y0, x1, y1)) in filed {
            for by in y0..=y1 {
                for bx in x0..=x1 {
                    let at = (by - lo.1) as usize * dims.0 as usize + (bx - lo.0) as usize;
                    buckets[at].push(n);
                }
            }
        }
        Self {
            id,
            rev: scene.cell_pass_rev,
            len: scene.cell_pass_len,
            refs_paint_rev: scene.cell_pass_paint_rev,
            images,
            missing_images,
            signed,
            missing_signed,
            origin: lo,
            dims,
            buckets,
            always,
            near_key: None,
            seen: vec![0; len],
            stamp: 0,
        }
    }

    /// Refreshes the cell-pass image/signed reference sets if
    /// [`Scene::cell_pass_paint_rev`] changed since they were last scanned
    /// (e.g., an in-place [`Item::depth`] mutation changed a tile depth or
    /// companion image index).
    fn refresh_refs(&mut self, scene: &Scene) {
        if self.refs_paint_rev == scene.cell_pass_paint_rev
            || self.rev != scene.cell_pass_rev
            || self.len != scene.cell_pass_len
            || scene.items.len() < self.len
        {
            return;
        }
        self.images.clear();
        self.images.resize(scene.images.len(), false);
        self.missing_images.clear();
        self.signed.clear();
        self.signed.resize(scene.signed.len(), false);
        self.missing_signed.clear();
        for item in &scene.items[..self.len] {
            Self::record_ref(&mut self.images, &mut self.missing_images, item.image);
            match item.depth {
                ItemDepth::Tile { depth: Some(d), .. } => {
                    Self::record_ref(&mut self.images, &mut self.missing_images, d);
                }
                ItemDepth::Profile {
                    companion: Some((ci, ..)),
                    ..
                } => {
                    Self::record_ref(&mut self.signed, &mut self.missing_signed, ci);
                }
                _ => {}
            }
        }
        self.refs_paint_rev = scene.cell_pass_paint_rev;
    }

    /// Whether the cell pass references image `id` (primary or tile depth).
    fn uses_image(&self, id: u32) -> bool {
        self.images
            .get(id as usize)
            .copied()
            .unwrap_or_else(|| self.missing_images.contains(&id))
    }

    /// Whether the cell pass references signed companion image `id`.
    fn uses_signed(&self, id: u32) -> bool {
        self.signed
            .get(id as usize)
            .copied()
            .unwrap_or_else(|| self.missing_signed.contains(&id))
    }

    /// Whether the cull holds for `scene`, whose images `resized` changed
    /// size since it was last asked.
    fn holds(&self, scene: &Scene, resized: &[u32]) -> bool {
        self.rev == scene.cell_pass_rev
            && self.len == scene.cell_pass_len
            && scene.items.len() >= self.len
            && !resized.iter().any(|&i| self.uses_image(i))
    }

    /// Puts into `out`, in scene order, the cell-pass items whose rectangle
    /// may meet the view of `origin` and `size`: every one that does.
    fn near(&mut self, origin: (i32, i32), size: (i32, i32), out: &mut Vec<u32>) {
        let range = if size.0 > 0 && size.1 > 0 && self.dims.0 > 0 {
            let x0 = (origin.0.div_euclid(CULL_BUCKET) - self.origin.0).max(0);
            let y0 = (origin.1.div_euclid(CULL_BUCKET) - self.origin.1).max(0);
            let x1 = ((origin.0 + size.0 - 1).div_euclid(CULL_BUCKET) - self.origin.0)
                .min(self.dims.0 - 1);
            let y1 = ((origin.1 + size.1 - 1).div_euclid(CULL_BUCKET) - self.origin.1)
                .min(self.dims.1 - 1);
            if x0 <= x1 && y0 <= y1 {
                (x0, y0, x1, y1)
            } else {
                (1, 0, 0, 0)
            }
        } else {
            (1, 0, 0, 0)
        };
        if self.near_key == Some(range) {
            return;
        }
        out.clear();
        self.stamp = self.stamp.wrapping_add(1);
        if self.stamp == 0 {
            self.seen.fill(0);
            self.stamp = 1;
        }
        let g = self.stamp;
        for &n in &self.always {
            let idx = n as usize;
            if self.seen[idx] != g {
                self.seen[idx] = g;
                out.push(n);
            }
        }
        if range.0 <= range.2 && range.1 <= range.3 {
            let stride = self.dims.0 as usize;
            for by in range.1..=range.3 {
                let row = (by as usize) * stride;
                for bx in range.0..=range.2 {
                    for &n in &self.buckets[row + bx as usize] {
                        let idx = n as usize;
                        if self.seen[idx] != g {
                            self.seen[idx] = g;
                            out.push(n);
                        }
                    }
                }
            }
        }
        out.sort_unstable();
        self.near_key = Some(range);
    }
}

/// Checks that `near` holds every cell-pass item of `scene` whose rectangle
/// meets `view` (debug builds: a cell pass changed without a new
/// [`Scene::cell_pass_rev`] shows here).
#[cfg(debug_assertions)]
fn check_near(scene: &Scene, view: &View, near: &[u32]) {
    let (ox, oy) = view.origin;
    let (w, h) = (view.size.0 as i32, view.size.1 as i32);
    for (n, item) in scene.items[..scene.cell_pass_len.min(scene.items.len())]
        .iter()
        .enumerate()
    {
        if item.stack.is_some() || item.image as usize >= scene.images.len() {
            continue;
        }
        let (l, t, r, b) = scene.bounds(item);
        let meets = r > ox && b > oy && l < ox + w && t < oy + h;
        assert!(
            !meets || near.binary_search(&(n as u32)).is_ok(),
            "cell-pass item {n} meets the view but the kept cull left it out: the cell pass \
             changed without a new Scene::cell_pass_rev (design: render (#113))"
        );
    }
}

/// Checks that every near cell-pass item still has the non-geometric
/// attributes (`paint`, `test`, `depth`, `group`, `provisional`) that
/// `prefix` was built from (debug builds: a cell-pass attribute mutation
/// without bumping [`Scene::cell_pass_paint_rev`] shows here).
#[cfg(debug_assertions)]
fn check_cell_prefix(scene: &Scene, prefix: &CellPrefix) {
    for &(n, paint, test, depth, group, provisional) in &prefix.near_attrs {
        let item = &scene.items[n as usize];
        assert!(
            (
                item.paint,
                item.test,
                item.depth,
                item.group,
                item.provisional
            ) == (paint, test, depth, group, provisional),
            "cell-pass item {n} attributes changed while Scene::cell_pass_paint_rev stayed at {}: \
             mutate cell-pass items via Scene::cell_pass_items_mut() or bump Scene::cell_pass_paint_rev",
            scene.cell_pass_paint_rev
        );
    }
}

/// Why the scene could not be uploaded.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadError(pub String);

impl std::fmt::Display for UploadError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for UploadError {}

impl MapRenderer {
    /// Uploads `scene` for drawing into targets of `target_format`
    /// ([`COLOR_FORMAT`] or its sRGB form). The pass always draws in
    /// [`COLOR_FORMAT`], through a view of that format, so the shader's
    /// sums (the mask, F9; translucency, F8; the shadow's halving, F7) work
    /// on the bytes the target stores and an sRGB target holds the bytes a
    /// [`COLOR_FORMAT`] one does (design: render (#531)). An sRGB target
    /// therefore lists [`COLOR_FORMAT`] among its view formats, as
    /// [`targets`] makes it. That view requires [`wgpu::DownlevelFlags::VIEW_FORMATS`].
    /// Another format is refused.
    pub fn new(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
    ) -> Result<Self, UploadError> {
        Self::with_side(device, queue, scene, target_format, ATLAS_SIDE)
    }

    /// [`Self::new`] with atlas layers of at most `side` × `side` (the
    /// device's limit lowers it further): tests fill a small atlas.
    pub fn with_side(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
        side: u32,
    ) -> Result<Self, UploadError> {
        // design: render (#531): the pass draws in COLOR_FORMAT, into a target of it or its sRGB form
        if target_format.remove_srgb_suffix() != COLOR_FORMAT {
            return Err(UploadError(format!(
                "a map target of {target_format:?}, not {COLOR_FORMAT:?} or its sRGB form"
            )));
        }
        let limits = device.limits();
        let side = limits.max_texture_dimension_2d.min(side).max(1);
        // Indexed images, then the signed companion depth images (their bytes
        // are the two's complement values). An empty image (a released one,
        // design: render (#104)) takes no place.
        let sizes: Vec<(u32, u32)> = scene
            .images
            .iter()
            .map(|i| (i.width(), i.height()))
            .chain(scene.signed.iter().map(|i| (i.width, i.height)))
            .collect();
        let max_layers = limits.max_texture_array_layers.max(1);
        let (mut slots, mut shelves) = pack(&sizes, side, max_layers);
        warn_absent(sizes.iter().copied().zip(slots.iter().copied()), side);
        let unplaced = sizes
            .iter()
            .zip(&slots)
            .filter(|&(&(w, h), s)| w > 0 && h > 0 && !too_large(w, h, side) && !s.present())
            .count();
        if unplaced > 0 {
            return Err(UploadError(format!(
                "{unplaced} images find no place in {max_layers} atlas layers"
            )));
        }
        let signed_slots = slots.split_off(scene.images.len());
        let sizes: Vec<(u32, u32)> = sizes[..scene.images.len()].to_vec();
        // On the GL backends a one-layer texture is a plain 2D texture and
        // cannot be viewed as an array, so the atlas always has two layers.
        // Spare layers take images added later: half again, at least
        // SPARE_LAYERS (design: render (#105)).
        let used = shelves.used_layers();
        let layers = used
            .saturating_add((used / 2).max(SPARE_LAYERS))
            .min(max_layers)
            .max(2);
        shelves.set_layers(layers);
        let gpu_atlas_copy = matches!(
            device.adapter_info().backend,
            wgpu::Backend::Vulkan
                | wgpu::Backend::Metal
                | wgpu::Backend::Dx12
                | wgpu::Backend::BrowserWebGpu
        );
        let atlas_texture = atlas_texture(device, side, layers, gpu_atlas_copy);
        // design: render (#105): each image written on its own, with no staging copy of the whole atlas
        let images = scene
            .images
            .iter()
            .map(|i| (i.width(), i.height(), i.pixels()))
            .chain(
                scene
                    .signed
                    .iter()
                    .map(|i| (i.width, i.height, bytemuck::cast_slice::<i8, u8>(&i.values))),
            );
        for ((w, h, pixels), &slot) in images.zip(slots.iter().chain(&signed_slots)) {
            write_image(queue, &atlas_texture, slot, w, h, pixels);
        }
        let (rows_texture, rows_per_column) = rows_texture(device, queue, scene, row_side(device))?;
        let view_buffer = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("map view"),
            size: std::mem::size_of::<ViewUniform>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("map"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: false },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
            ],
        });
        let alpha = alpha_texture(device, queue, (1, 1), true);
        let backdrop = backdrop_texture(device, (1, 1));
        let bind_group = bind_group(
            device,
            &layout,
            &view_buffer,
            &atlas_texture,
            &rows_texture,
            &alpha,
            &backdrop,
        );
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("map"),
            source: wgpu::ShaderSource::Wgsl(SHADER_SOURCE.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("map"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let attributes = wgpu::vertex_attr_array![
            0 => Uint32x4, 1 => Sint32x4, 2 => Uint32x4, 3 => Uint32x4, 4 => Sint32x4
        ];
        // design: render (#117): a spot's pipeline reads the compact spot buffer
        let spot_attributes = wgpu::vertex_attr_array![0 => Sint32x4, 1 => Uint32x2];
        let make = |role: Role| {
            let (entry, stride, attributes): (_, _, &[wgpu::VertexAttribute]) = if role.spot() {
                (
                    "vs_spot",
                    std::mem::size_of::<SpotInstance>(),
                    &spot_attributes,
                )
            } else {
                ("vs_main", std::mem::size_of::<Instance>(), &attributes)
            };
            let (compare, write) = match role {
                Role::Tile => (wgpu::CompareFunction::LessEqual, true),
                Role::Writer => (wgpu::CompareFunction::Less, true),
                Role::Reader => (wgpu::CompareFunction::Less, false),
                // spec: S-0102 claim 25 (a drawing with no depth test neither reads nor writes depth)
                Role::Ignore => (wgpu::CompareFunction::Always, false),
                // spec: S-0102 claim 9 (depth ≤ stored), claim 27 (stored with the switch on)
                Role::TileShadow => (wgpu::CompareFunction::LessEqual, true),
                Role::TileShadowReader => (wgpu::CompareFunction::LessEqual, false),
                Role::BlendTile => (wgpu::CompareFunction::LessEqual, true),
                Role::BlendWriter => (wgpu::CompareFunction::Less, true),
                Role::BlendReader => (wgpu::CompareFunction::Less, false),
                Role::BlendIgnore => (wgpu::CompareFunction::Always, false),
                // spec: S-0518 claim 20 (a beam reads depth and never writes it; strictly less passes)
                Role::Spot => (wgpu::CompareFunction::Less, false),
                // spec: S-0519 claim 27 (the end marker has no depth test)
                Role::SpotIgnore => (wgpu::CompareFunction::Always, false),
            };
            // design: render (#114): source + target × source alpha; `fs_main` gives an opaque
            // drawing alpha 0 (its own colour) and a shadow black with alpha `SHADOW_FACTOR`
            // (the target darkened), so bodies and shadows share a pipeline and a draw
            let blend = matches!(
                role,
                Role::Writer
                    | Role::Reader
                    | Role::Ignore
                    | Role::TileShadow
                    | Role::TileShadowReader
            )
            .then_some(wgpu::BlendState {
                color: wgpu::BlendComponent {
                    src_factor: wgpu::BlendFactor::One,
                    dst_factor: wgpu::BlendFactor::SrcAlpha,
                    operation: wgpu::BlendOperation::Add,
                },
                alpha: wgpu::BlendComponent::OVER,
            });
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("map"),
                layout: Some(&pipeline_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: stride as u64,
                        step_mode: wgpu::VertexStepMode::Instance,
                        attributes,
                    })],
                },
                primitive: wgpu::PrimitiveState::default(),
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(write),
                    depth_compare: Some(compare),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState::default(),
                }),
                multisample: wgpu::MultisampleState::default(),
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(if role.spot() { "fs_spot" } else { "fs_main" }),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        // design: render (#531): COLOR_FORMAT whatever the target's form
                        format: COLOR_FORMAT,
                        blend,
                        write_mask: wgpu::ColorWrites::COLOR,
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        };
        let pipelines = ROLES.map(make);
        let instance_capacity = 1024;
        let instances = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("map instances"),
            size: (instance_capacity * std::mem::size_of::<Instance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let spot_capacity = 1024;
        let spot_buffer = Self::spot_buffer(device, spot_capacity);
        Ok(Self {
            pipelines,
            bind_group,
            layout,
            view_buffer,
            instances,
            instance_capacity,
            spot_buffer,
            spot_capacity,
            slots,
            sizes,
            signed_slots,
            rows_per_column,
            atlas: atlas_texture,
            atlas_layers: layers,
            gpu_atlas_copy,
            max_layers,
            shelves,
            row_count: scene.rows.len(),
            rewrites_seen: scene.rewrites,
            row_rewrites_seen: scene.row_rewrites,
            rows: rows_texture,
            alpha: (alpha, (1, 1)),
            alpha_default: true,
            alpha_held: Vec::new(),
            alpha_tag: None,
            alpha_scratch: Vec::new(),
            backdrop,
            stats: MapStats::default(),
            list: Vec::new(),
            rects: Vec::new(),
            spare: Vec::new(),
            list_held: false,
            atlas_slot_rev: 0,
            next_cull_id: 0,
            cull: None,
            cell_prefix: None,
            cell_prefix_hits: 0,
            resized: Vec::new(),
            near: Vec::new(),
            spot_layout: None,
        })
    }

    /// A spot buffer of `capacity` instances.
    fn spot_buffer(device: &wgpu::Device, capacity: usize) -> wgpu::Buffer {
        device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("map spots"),
            size: (capacity * std::mem::size_of::<SpotInstance>()) as u64,
            usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// The counters since the last call (or the upload), and a fresh start.
    pub fn take_stats(&mut self) -> MapStats {
        std::mem::take(&mut self.stats)
    }

    /// Cumulative number of frames rendered using the cached cell-pass
    /// instance prefix.
    pub fn cell_prefix_hits(&self) -> u64 {
        self.cell_prefix_hits
    }

    /// How full the atlas and the row texture are now.
    pub fn atlas_use(&self) -> AtlasUse {
        AtlasUse {
            side: self.shelves.side,
            layers: self.atlas_layers,
            committed_px: self.shelves.committed(),
            rows: self.row_count,
        }
    }

    /// Uploads what `scene` gained since the upload or the last sync: images
    /// appended to [`Scene::images`] go into the atlas's free space, images
    /// rewritten in place ([`Scene::replace_image`], [`Scene::resize_image`])
    /// are written again, into their own slots or, at another size, into
    /// new ones (their old places are freed), and palette rows appended to
    /// [`Scene::rows`] are written into the row texture's room, or replace
    /// it with a roomier one when it is full, and rows rewritten in place
    /// ([`Scene::replace_rows`]) are written again (design: render (#107)).
    /// Images and rows already uploaded must otherwise be unchanged. When
    /// nothing fits, the atlas
    /// grows (design: render (#105)). Fails when it cannot grow any more
    /// (the device's layer limit) or the scene lost images; upload the
    /// scene anew then, which packs only the images it holds.
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
    ) -> Result<(), UploadError> {
        if scene.images.len() < self.slots.len() || scene.signed.len() < self.signed_slots.len() {
            return Err(UploadError("the scene lost images".into()));
        }
        if scene.rewrites != self.rewrites_seen {
            // design: perf (#549): only those rewritten since, in index order as before
            for id in scene.rewritten_since(self.rewrites_seen) {
                let i = id as usize;
                let (Some(&slot), Some(img)) = (self.slots.get(i), scene.images.get(i)) else {
                    continue;
                };
                let size = (img.width(), img.height());
                if size == self.sizes[i] {
                    // A change in alpha can add or remove a backdrop copy
                    // in the cached batches without changing any geometry.
                    if scene.is_rgba(id) && self.cull.as_ref().is_some_and(|c| c.uses_image(id)) {
                        self.cell_prefix = None;
                    }
                    self.write(queue, slot, size.0, size.1, img.pixels());
                    continue;
                }
                // design: render (#105): a rewrite at another size leaves its place for a new one
                if slot.present() {
                    self.shelves.free(slot, self.sizes[i].0);
                }
                self.slots[i] = Slot::ABSENT;
                self.sizes[i] = size;
                // design: render (#113): the items that draw it may cover other buckets now
                self.resized.push(id);
                if let Some(c) = &mut self.cull {
                    c.refresh_refs(scene);
                }
                if self.cull.as_ref().is_none_or(|c| c.uses_image(id)) {
                    self.atlas_slot_rev = self.atlas_slot_rev.wrapping_add(1);
                }
                let slot = self.place(device, queue, scene, size)?;
                self.slots[i] = slot;
                self.write(queue, slot, size.0, size.1, img.pixels());
            }
            self.rewrites_seen = scene.rewrites;
        }
        if self.slots.len() < scene.images.len()
            && let Some(c) = &mut self.cull
        {
            c.refresh_refs(scene);
        }
        for i in self.slots.len()..scene.images.len() {
            let img = &scene.images[i];
            let size = (img.width(), img.height());
            // Unplaced while it finds a place, so a growth leaves it out.
            self.slots.push(Slot::ABSENT);
            self.sizes.push(size);
            if self.cull.as_ref().is_some_and(|c| c.uses_image(i as u32)) {
                self.atlas_slot_rev = self.atlas_slot_rev.wrapping_add(1);
            }
            let slot = self.place(device, queue, scene, size)?;
            self.slots[i] = slot;
            self.write(queue, slot, size.0, size.1, img.pixels());
        }
        if self.signed_slots.len() < scene.signed.len()
            && let Some(c) = &mut self.cull
        {
            c.refresh_refs(scene);
        }
        for i in self.signed_slots.len()..scene.signed.len() {
            let img = &scene.signed[i];
            self.signed_slots.push(Slot::ABSENT);
            if self.cull.as_ref().is_some_and(|c| c.uses_signed(i as u32)) {
                self.atlas_slot_rev = self.atlas_slot_rev.wrapping_add(1);
            }
            let slot = self.place(device, queue, scene, (img.width, img.height))?;
            self.signed_slots[i] = slot;
            let bytes = bytemuck::cast_slice::<i8, u8>(&img.values);
            self.write(queue, slot, img.width, img.height, bytes);
        }
        if scene.row_rewrites != self.row_rewrites_seen {
            // design: render (#107): rows rewritten in place (a freed table's rows taken by
            // another) are written again, in runs of neighbouring rows
            let held = self.row_count.min(scene.rows.len());
            let mut run: Option<(usize, usize)> = None;
            // design: perf (#549): only the rows rewritten since, in row order as before
            for r in scene.rows_rewritten_since(self.row_rewrites_seen) {
                let r = r as usize;
                if r >= held {
                    continue;
                }
                run = match run {
                    Some((start, end)) if end == r => Some((start, r + 1)),
                    Some((start, end)) => {
                        self.write_row_range(queue, scene, start, end);
                        Some((r, r + 1))
                    }
                    None => Some((r, r + 1)),
                };
            }
            if let Some((start, end)) = run {
                self.write_row_range(queue, scene, start, end);
            }
            self.row_rewrites_seen = scene.row_rewrites;
        }
        let room = (self.rows.width() / 256 * self.rows_per_column) as usize;
        if scene.rows.len() > self.row_count && scene.rows.len() <= room {
            // design: render (#107): rows appended within the texture's room are written on
            // their own
            self.write_row_range(queue, scene, self.row_count, scene.rows.len());
            self.row_count = scene.rows.len();
        } else if scene.rows.len() != self.row_count {
            let (rows, per_column) = rows_texture(device, queue, scene, row_side(device))?;
            self.stats.uploads += 1;
            self.stats.upload_bytes += u64::from(rows.width()) * u64::from(rows.height()) * 4;
            self.bind_group = bind_group(
                device,
                &self.layout,
                &self.view_buffer,
                &self.atlas,
                &rows,
                &self.alpha.0,
                &self.backdrop,
            );
            self.rows = rows;
            self.rows_per_column = per_column;
            self.row_count = scene.rows.len();
        }
        Ok(())
    }

    /// Writes `scene`'s rows `start .. end` into the row texture, which has
    /// room for them, a run of rows per column (design: render (#107)).
    fn write_row_range(&mut self, queue: &wgpu::Queue, scene: &Scene, start: usize, end: usize) {
        let per_column = self.rows_per_column as usize;
        let last = end.min(scene.rows.len());
        let mut r = start;
        while r < last {
            let (col, y) = (r / per_column, r % per_column);
            let end = last.min((col + 1) * per_column);
            let bytes: Vec<u8> = scene.rows[r..end].iter().flat_map(row_texels).collect();
            let n = (end - r) as u32;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.rows,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: col as u32 * 256,
                        y: y as u32,
                        z: 0,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                &bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(256 * 4),
                    rows_per_image: Some(n),
                },
                wgpu::Extent3d {
                    width: 256,
                    height: n,
                    depth_or_array_layers: 1,
                },
            );
            self.stats.uploads += 1;
            self.stats.upload_bytes += bytes.len() as u64;
            r = end;
        }
    }

    /// A place in the atlas for a `size` image: [`Slot::ABSENT`] for an
    /// empty image or one larger than a layer (with a warning), else a
    /// free place, growing the atlas when there is none (design: render
    /// (#105)).
    fn place(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        (w, h): (u32, u32),
    ) -> Result<Slot, UploadError> {
        let side = self.shelves.side;
        if w == 0 || h == 0 {
            return Ok(Slot::ABSENT);
        }
        if too_large(w, h, side) {
            // design: render (#108): left out with no place used, so no rebuild follows
            warn_absent([((w, h), Slot::ABSENT)], side);
            return Ok(Slot::ABSENT);
        }
        loop {
            if let Some(slot) = self.shelves.place(w, h) {
                return Ok(slot);
            }
            self.grow(device, queue, scene)?;
        }
    }

    /// Grows the atlas by [`grown_layers`]: copies existing layers on the GPU
    /// on backends that support 2D-array texture copies (`Vulkan`, `Metal`,
    /// `Dx12`, `BrowserWebGpu`) via an immediate copy-only command submission
    /// so strict queue ordering is preserved (`write_texture` -> GPU copy ->
    /// subsequent `write_texture`), and re-uploads from `scene` on GL/WebGL2
    /// backends where array-layer GPU copies are unreliable. The slots,
    /// pipelines, row texture and targets stay (design: render (#105)). Fails
    /// at the device's layer limit.
    fn grow(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
    ) -> Result<(), UploadError> {
        let layers = grown_layers(self.atlas_layers, self.max_layers);
        if layers <= self.atlas_layers {
            return Err(UploadError(format!(
                "the atlas is full at the device's limit of {} layers",
                self.max_layers
            )));
        }
        let side = self.shelves.side;
        let atlas = atlas_texture(device, side, layers, self.gpu_atlas_copy);
        if self.gpu_atlas_copy {
            let copy_layers = self.shelves.used_layers().min(self.atlas_layers);
            if copy_layers > 0 {
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("map atlas grow"),
                });
                for layer in 0..copy_layers {
                    encoder.copy_texture_to_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.atlas,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: layer,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: &atlas,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: layer,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::Extent3d {
                            width: side,
                            height: side,
                            depth_or_array_layers: 1,
                        },
                    );
                }
                queue.submit([encoder.finish()]);
            }
        } else {
            for (i, &slot) in self.slots.iter().enumerate() {
                let img = &scene.images[i];
                // An image rewritten at another size and not yet moved is written
                // when it is.
                if (img.width(), img.height()) == self.sizes[i]
                    && img.width() > 0
                    && img.height() > 0
                    && slot.present()
                {
                    self.stats.uploads += 1;
                    self.stats.upload_bytes += u64::from(img.width()) * u64::from(img.height());
                    write_image(queue, &atlas, slot, img.width(), img.height(), img.pixels());
                }
            }
            for (img, &slot) in scene.signed.iter().zip(&self.signed_slots) {
                if img.width > 0 && img.height > 0 && slot.present() {
                    self.stats.uploads += 1;
                    self.stats.upload_bytes += u64::from(img.width) * u64::from(img.height);
                    let bytes = bytemuck::cast_slice::<i8, u8>(&img.values);
                    write_image(queue, &atlas, slot, img.width, img.height, bytes);
                }
            }
        }
        self.shelves.set_layers(layers);
        self.atlas = atlas;
        self.atlas_layers = layers;
        self.bind_group = bind_group(
            device,
            &self.layout,
            &self.view_buffer,
            &self.atlas,
            &self.rows,
            &self.alpha.0,
            &self.backdrop,
        );
        log::info!("the battlefield atlas grew to {layers} layers of {side} × {side}");
        Ok(())
    }

    /// Writes a `w` × `h` image of bytes `pixels` into the atlas at `slot`.
    fn write(&mut self, queue: &wgpu::Queue, slot: Slot, w: u32, h: u32, pixels: &[u8]) {
        if w > 0 && h > 0 && slot.present() {
            self.stats.uploads += 1;
            self.stats.upload_bytes += u64::from(w) * u64::from(h);
            write_image(queue, &self.atlas, slot, w, h, pixels);
        }
    }

    /// Records the scene for `view` into `encoder`, rendering into `target`
    /// (a [`COLOR_FORMAT`] texture of the view's size, or one of its sRGB
    /// form, that can be copied from, as [`targets`] makes it) with `depth`
    /// (a [`DEPTH_FORMAT`] view
    /// of the same size). Returns the number of items drawn.
    #[allow(clippy::too_many_arguments)]
    pub fn render(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        depth: &wgpu::TextureView,
        scene: &Scene,
        view: &View,
        filter: &Filter,
        q: &ComposeQuirks,
    ) -> usize {
        self.render_lit(
            device, queue, encoder, target, depth, scene, view, filter, q, None,
        )
    }

    /// [`Self::render`] with the light-alpha values `alpha` of the view's
    /// pixels, row by row (S-0110 claims 5 and 6; `None`: 127 everywhere).
    ///
    /// A translucent item (S-0102 claim 32) blends with the pixels drawn
    /// before it: the pass ends before it, the target's pixels under it
    /// are copied to the backdrop texture, and the pass resumes, so the
    /// shader applies F8 to the packed channels exactly, as the CPU
    /// reference does. The copy takes the stored bytes, of a target of
    /// [`COLOR_FORMAT`] or its sRGB form alike (design: render (#531)).
    #[allow(clippy::too_many_arguments)]
    pub fn render_lit(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        depth: &wgpu::TextureView,
        scene: &Scene,
        view: &View,
        filter: &Filter,
        q: &ComposeQuirks,
        alpha: Option<&[u8]>,
    ) -> usize {
        self.render_lit_tagged(
            device,
            queue,
            encoder,
            target,
            depth,
            scene,
            view,
            filter,
            q,
            alpha.map(|a| (a, None)),
        )
    }

    /// [`Self::render_lit`] with values the caller may tag: values given
    /// under the tag the renderer holds are taken to be the held ones, not
    /// compared or uploaded again. A caller gives a new tag whenever the
    /// values may have changed; untagged values are compared.
    ///
    /// design: render (#119): the caller knows when its kept values stay,
    /// so a frame that keeps them skips a compare of the view-sized buffer.
    #[allow(clippy::too_many_arguments)]
    pub fn render_lit_tagged(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: &wgpu::Texture,
        depth: &wgpu::TextureView,
        scene: &Scene,
        view: &View,
        filter: &Filter,
        q: &ComposeQuirks,
        alpha: Option<(&[u8], Option<u64>)>,
    ) -> usize {
        // design: render (#531): drawn through a COLOR_FORMAT view, the target's own or its sRGB form's
        let target_view = target.create_view(&wgpu::TextureViewDescriptor {
            format: Some(COLOR_FORMAT),
            ..Default::default()
        });
        self.render_lit_into(
            device,
            queue,
            encoder,
            (target, &target_view),
            depth,
            scene,
            view,
            filter,
            q,
            alpha,
        )
    }

    /// [`Self::render_lit_tagged`] into `target` through `target.1`, a
    /// [`COLOR_FORMAT`] view of `target.0` (its default view, or for an
    /// sRGB target a view of its [`COLOR_FORMAT`] form, design: render
    /// (#531)) that the caller keeps from frame to frame (#130).
    #[allow(clippy::too_many_arguments)]
    pub fn render_lit_into(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        encoder: &mut wgpu::CommandEncoder,
        target: (&wgpu::Texture, &wgpu::TextureView),
        depth: &wgpu::TextureView,
        scene: &Scene,
        view: &View,
        filter: &Filter,
        q: &ComposeQuirks,
        alpha: Option<(&[u8], Option<u64>)>,
    ) -> usize {
        let (target, target_view) = target;
        self.set_alpha(device, queue, view.size, alpha);
        let uniform = ViewUniform {
            origin: [view.origin.0, view.origin.1],
            size: [view.size.0 as i32, view.size.1 as i32],
            reference: view.reference,
            rows_per_column: self.rows_per_column as i32,
            // design: render (#151): a pixel whose shade row is past the scene's rows is not drawn, as on the CPU (compose::Frame::paint)
            rows: i32::try_from(scene.rows.len()).unwrap_or(i32::MAX),
            // spec: S-0607 claim 25 (no wave pixel within the margin of the view's edges)
            wave_margin: crate::spots::WAVE_MARGIN,
        };
        queue.write_buffer(&self.view_buffer, 0, bytemuck::bytes_of(&uniform));
        let (ox, oy) = view.origin;
        let (w, h) = (view.size.0 as i32, view.size.1 as i32);
        let filter_mask = filter.group_mask();
        // design: render (#117): the spot groups' instances, built and uploaded only when their
        // spots change; a frame picks the batches that meet its view
        let spots = self.sync_spots(device, queue, scene, view, filter, filter_mask);
        let mut spots_drawn = 0;
        let mut push_spots = |gi: usize, g: &SpotGroup, batches: &mut Vec<Batch>| {
            if filter.shows_spots_with_mask(g, filter_mask) {
                spots_drawn += spots.push_group(gi, view, batches);
            }
        };
        // Runs of instances that share a pipeline; a translucent item is a
        // run of its own, with the view rectangle it covers. A spot run's
        // range is in the spot buffer.
        let mut batches: Vec<Batch> = Vec::new();
        let mut spot_groups = scene.spots.iter().enumerate().peekable();
        // design: render (#113): the cell pass's items that may meet the view, from the cull
        // kept while the cell pass stays, then every item of the object pass; an item left out
        // would draw no pixel, so the instances and their order are those of every item
        let cell_len = scene.cell_pass_len.min(scene.items.len());
        if !self
            .cull
            .as_ref()
            .is_some_and(|c| c.holds(scene, &self.resized))
        {
            self.cull = (cell_len > 0).then(|| {
                self.next_cull_id = self.next_cull_id.wrapping_add(1);
                CellCull::new(scene, self.next_cull_id, self.cull.take())
            });
            if self.cull.is_none() {
                self.near.clear();
            }
            self.cell_prefix = None;
        }
        self.resized.clear();
        let no_spots_before_cell_len = scene.spots.iter().all(|g| g.at >= cell_len);
        let prefix_key = (cell_len > 0 && no_spots_before_cell_len).then(|| CellPrefixKey {
            cull_id: self.cull.as_ref().map_or(0, |c| c.id),
            cell_pass_rev: scene.cell_pass_rev,
            cell_pass_paint_rev: scene.cell_pass_paint_rev,
            cell_pass_len: cell_len,
            atlas_slot_rev: self.atlas_slot_rev,
            origin: view.origin,
            size: view.size,
            filter_mask,
            filter_provisional: filter.provisional,
            cell_pass_shadows_write_depth: q.cell_pass_shadows_write_depth,
            rows_len: scene.rows.len(),
        });
        let prefix_hit = self.list_held
            && prefix_key.is_some()
            && self.cell_prefix.as_ref().map(|p| p.key) == prefix_key;

        if !prefix_hit {
            let mut near = std::mem::take(&mut self.near);
            match &mut self.cull {
                Some(c) => c.near(view.origin, (w, h), &mut near),
                None => near.clear(),
            }
            self.near = near;
        }
        #[cfg(debug_assertions)]
        check_near(scene, view, &self.near);

        let slots = &self.slots;
        let signed_slots = &self.signed_slots;
        let mut items_seen = 0usize;
        let emit_item = |base: &crate::scene::Item,
                         j: i32,
                         base_index: usize,
                         items_seen: &mut usize,
                         out_list: &mut Vec<Instance>,
                         rects: &mut Vec<[u32; 4]>,
                         batches: &mut Vec<Batch>| {
            *items_seen += 1;
            // Copy 0 is the item itself; a higher copy moves only its row and bias.
            let moved;
            let item = if j == 0 {
                base
            } else {
                moved = base.copy(j);
                &moved
            };
            if !filter.shows_with_mask(item, filter_mask) {
                return;
            }
            let (l, t, r, b) = scene.bounds(item);
            // spec: S-0101 F4b (an image is drawn iff its drawn extent meets the view; a bounds miss draws no pixel)
            if r <= ox || b <= oy || l >= ox + w || t >= oy + h {
                return;
            }
            let img = &scene.images[item.image as usize];
            let slot = slots[item.image as usize];
            if !slot.present() {
                // design: render (#108): an image larger than the atlas is not drawn
                return;
            }
            let mut companion_rect = [0; 4];
            if let ItemDepth::Tile { depth: Some(d), .. } = item.depth
                && let Some(di) = scene.images.get(d as usize)
            {
                // design: render (#151): a tile's depth image size in `companion` (z, w); past it e = 0, as the CPU reads (compose::Frame::draw)
                companion_rect = [0, 0, di.width() as i32, di.height() as i32];
            }
            let (mut role, flags, bias, reference_row, depth_slot) = match item.depth {
                ItemDepth::Tile {
                    depth,
                    reference_row,
                } => (
                    // spec: S-0102 claim 9 (a tile without depth data does not touch the buffer: it neither reads nor writes depth)
                    // design: render (#531): with depth data, the item's own test and paint choose, as on the CPU
                    Role::of(
                        item.paint,
                        if depth.is_some() {
                            item.test
                        } else {
                            DepthTest::Ignore
                        },
                        q,
                    ),
                    0u32,
                    0,
                    reference_row,
                    // spec: S-0102 F3 (an empty depth image gives e = 0 everywhere, as the CPU reads
                    // past an image); design: render (#531): it takes no atlas slot and is no reason
                    // to leave the tile out
                    depth
                        .filter(|&d| {
                            scene
                                .images
                                .get(d as usize)
                                .is_some_and(|i| i.width() > 0 && i.height() > 0)
                        })
                        .map(|d| slots[d as usize]),
                ),
                ItemDepth::Profile {
                    profile,
                    bias,
                    companion,
                } => {
                    let mut kind = match profile {
                        Profile::Flat => 1,
                        Profile::Slope => 2,
                        Profile::Upright => 3,
                    };
                    // spec: S-0102 F2, F5 (a companion depth image: bit 2 of the flags, its atlas
                    // slot in the depth fields, its world rectangle in `companion`)
                    let companion_slot = companion.map(|(i, cx, cy)| {
                        let img = &scene.signed[i as usize];
                        kind |= 4;
                        companion_rect = [cx, cy, img.width as i32, img.height as i32];
                        signed_slots[i as usize]
                    });
                    (
                        Role::of(item.paint, item.test, q),
                        kind,
                        bias,
                        0,
                        companion_slot,
                    )
                }
            };
            // `diamond` holds the diamond flag in bit 0, the translucency
            // code in bits 1 and 2, the pixel-particle flag in bit 3, the
            // shadow flag in bit 4 and the protection colour mask in bits 16
            // to 31.
            let (row, diamond, shade_rows, rho) = match item.paint {
                Paint::Row(r) => (r as u32, 0, 0, 0),
                // spec: S-0010 claim 22 (a diamond has no transparent index)
                Paint::Diamond(r) => (r as u32, 1, 0, 0),
                // spec: S-0102 claim 34, F9 (the opaque drawing's mask K)
                Paint::Lit(s) => (
                    s.base,
                    u32::from(s.mask) << 16,
                    u32::from(s.rows),
                    u32::from(s.rho),
                ),
                Paint::LitDiamond(s) => (
                    s.base,
                    1 | (u32::from(s.mask) << 16),
                    u32::from(s.rows),
                    u32::from(s.rho),
                ),
                // spec: S-0102 claim 32 (codes 1 to 3 blend by F8)
                Paint::Translucent(s, t) => {
                    (s.base, t.code() << 1, u32::from(s.rows), u32::from(s.rho))
                }
                // design: render (#114): bit 4 marks a shadow
                Paint::Shadow => (0, 1 << 4, 0, 0),
                // spec: S-0616 claim 28 (a pixel particle's own colour, flagged by bit 3)
                Paint::Pixel(c) => (
                    (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b),
                    1 << 3,
                    0,
                    0,
                ),
            };
            if depth_slot.is_some_and(|s| !s.present()) {
                // design: render (#108): nor is an item whose depth image is larger than the atlas
                return;
            }
            if item.paint.uses_image_colour() && row as usize >= scene.rows.len() {
                // As the CPU reference (compose::Frame::draw): a drawing
                // whose first palette row is missing is not drawn.
                return;
            }
            let ds = depth_slot.unwrap_or(Slot {
                x: 0,
                y: 0,
                layer: NO_IMAGE,
            });
            let mut paint = [row, diamond, shade_rows, rho];
            if item.paint.uses_image_colour()
                && let Some(&partial) = scene.colours.get(&item.image)
            {
                let colour = slots[item.image as usize + 1];
                if !colour.present() {
                    return;
                }
                // A 4096² row texture has at most 65536 rows. Pack their
                // base and count together to leave room for the RGBA slot
                // without growing every instance or adding a sampler.
                paint = [
                    row | (shade_rows << 16),
                    diamond | (1 << 5),
                    colour.x | (colour.y << 16),
                    rho | (colour.layer << 16),
                ];
                if partial {
                    role = match role {
                        Role::Tile => Role::BlendTile,
                        Role::Writer => Role::BlendWriter,
                        Role::Reader => Role::BlendReader,
                        Role::Ignore => Role::BlendIgnore,
                        other => other,
                    };
                }
            }
            out_list.push(Instance {
                image: [
                    slot.x,
                    slot.y,
                    slot.layer,
                    img.width() | (img.height() << 16),
                ],
                place: [item.x, item.y, bias, reference_row],
                depth: [ds.x, ds.y, ds.layer, flags],
                paint,
                companion: companion_rect,
            });
            let idx = (base_index + out_list.len() - 1) as u32;
            let n = idx + 1;
            // The view pixels the item covers (a translucent item blends
            // with them).
            let x0 = (l - ox).max(0) as u32;
            let y0 = (t - oy).max(0) as u32;
            let x1 = (r - ox).min(w) as u32;
            let y1 = (b - oy).min(h) as u32;
            let rect = [x0, y0, x1 - x0, y1 - y0];
            rects.push(rect);
            let aabb = [x0, y0, x1, y1];
            if role.translucent() {
                batches.push(Batch::item(role, idx..n, Some(rect), aabb));
                return;
            }
            match batches.last_mut() {
                Some(last)
                    if last.copy.is_none()
                        && !last.role.spot()
                        && last.role == role
                        && last.range.end == idx =>
                {
                    last.range.end = n;
                    last.aabb[0] = last.aabb[0].min(x0);
                    last.aabb[1] = last.aabb[1].min(y0);
                    last.aabb[2] = last.aabb[2].max(x1);
                    last.aabb[3] = last.aabb[3].max(y1);
                }
                _ => batches.push(Batch::item(role, idx..n, None, aabb)),
            }
        };

        let mut rects: Vec<[u32; 4]> = std::mem::take(&mut self.rects);
        let mut work: Vec<Instance> = std::mem::take(&mut self.spare);
        work.clear();
        let prefix_instances = if prefix_hit {
            let prefix = self.cell_prefix.as_ref().expect("prefix hit");
            #[cfg(debug_assertions)]
            check_cell_prefix(scene, prefix);
            self.cell_prefix_hits = self.cell_prefix_hits.wrapping_add(1);
            items_seen += prefix.items;
            batches.extend_from_slice(&prefix.batches);
            rects.truncate(prefix.instances);
            prefix.instances
        } else {
            rects.clear();
            // spec: S-0109 claim 27 (a stack's copies, lowest first, as many as the view's top row allows)
            // design: render (#127): of those, the copies that may meet the view, found directly;
            // the others draw no pixel (S-0101 F4b)
            for &n in &self.near {
                let n = n as usize;
                while let Some((gi, g)) = spot_groups.next_if(|(_, g)| g.at <= n) {
                    push_spots(gi, g, &mut batches);
                }
                let base = &scene.items[n];
                for j in scene.copies_in(base, view.origin, view.size) {
                    emit_item(
                        base,
                        j,
                        0,
                        &mut items_seen,
                        &mut work,
                        &mut rects,
                        &mut batches,
                    );
                }
            }
            self.cell_prefix = prefix_key.map(|key| CellPrefix {
                key,
                instances: work.len(),
                items: items_seen,
                batches: batches.clone(),
                #[cfg(debug_assertions)]
                near_attrs: self
                    .near
                    .iter()
                    .map(|&n| {
                        let it = &scene.items[n as usize];
                        (n, it.paint, it.test, it.depth, it.group, it.provisional)
                    })
                    .collect(),
            });
            0
        };
        for n in cell_len..scene.items.len() {
            while let Some((gi, g)) = spot_groups.next_if(|(_, g)| g.at <= n) {
                push_spots(gi, g, &mut batches);
            }
            let base = &scene.items[n];
            for j in scene.copies_in(base, view.origin, view.size) {
                emit_item(
                    base,
                    j,
                    prefix_instances,
                    &mut items_seen,
                    &mut work,
                    &mut rects,
                    &mut batches,
                );
            }
        }
        for (gi, g) in spot_groups {
            push_spots(gi, g, &mut batches);
        }
        let total = prefix_instances + work.len();
        if total > self.instance_capacity {
            self.instance_capacity = total.next_power_of_two();
            self.instances = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("map instances"),
                size: (self.instance_capacity * std::mem::size_of::<Instance>()) as u64,
                usage: wgpu::BufferUsages::VERTEX | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.list_held = false;
        }
        // design: render (#113): the instances the buffer already holds at their places (the
        // last frame's, up to the first that differs) are not written again
        let same = if self.list_held {
            prefix_instances
                + work
                    .iter()
                    .zip(&self.list[prefix_instances..])
                    .take_while(|(a, b)| bytemuck::bytes_of(*a) == bytemuck::bytes_of(*b))
                    .count()
        } else {
            0
        };
        if prefix_instances > 0 {
            self.list.truncate(prefix_instances);
            self.list.extend_from_slice(&work);
            self.spare = work;
        } else {
            self.spare = std::mem::replace(&mut self.list, work);
        }
        if same < self.list.len() {
            let at = (same * std::mem::size_of::<Instance>()) as u64;
            queue.write_buffer(
                &self.instances,
                at,
                bytemuck::cast_slice(&self.list[same..]),
            );
            self.stats.uploads += 1;
            self.stats.upload_bytes += std::mem::size_of_val(&self.list[same..]) as u64;
        }
        self.list_held = true;
        self.stats.items += items_seen;
        self.stats.instances += self.list.len() + spots_drawn;
        let begin = |encoder: &mut wgpu::CommandEncoder, first: bool| {
            let mut pass = encoder
                .begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("map"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: target_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: if first {
                                wgpu::LoadOp::Clear(wgpu::Color::BLACK)
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: depth,
                        // spec: S-0102 claim 8 (the depth buffer is filled with 65535 on a full redraw)
                        depth_ops: Some(wgpu::Operations {
                            load: if first {
                                wgpu::LoadOp::Clear(
                                    f32::from(crate::compose::DEPTH_CLEAR) / 65536.0,
                                )
                            } else {
                                wgpu::LoadOp::Load
                            },
                            store: wgpu::StoreOp::Store,
                        }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                })
                .forget_lifetime();
            pass.set_bind_group(0, &self.bind_group, &[]);
            pass.set_vertex_buffer(0, self.instances.slice(..));
            pass
        };
        let mut first = true;
        let drawn_meets = |b: &Batch, c: &[u32; 4]| {
            if b.role.spot() {
                spots.meets_batch(b.spot_batch as usize, c, view)
            } else {
                let cx1 = c[0] + c[2];
                let cy1 = c[1] + c[3];
                if b.aabb[2] <= c[0] || cx1 <= b.aabb[0] || b.aabb[3] <= c[1] || cy1 <= b.aabb[1] {
                    return false;
                }
                if b.range.end - b.range.start == 1 {
                    return true;
                }
                rects[b.range.start as usize..b.range.end as usize]
                    .iter()
                    .any(|d| meets(d, c))
            }
        };
        for (mut copies, run) in passes_by(batches, drawn_meets) {
            coalesce_copies(&mut copies);
            for [x, y, cw, ch] in copies {
                // spec: S-0102 claim 32 (a translucent pixel blends with the already-painted
                // destination: the pixels drawn so far are copied before the item is drawn)
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: target,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x, y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.backdrop,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x, y, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: cw,
                        height: ch,
                        depth_or_array_layers: 1,
                    },
                );
                self.stats.copies += 1;
                self.stats.copied_px += u64::from(cw) * u64::from(ch);
            }
            let mut pass = begin(encoder, first);
            first = false;
            self.stats.passes += 1;
            // `begin` binds the instance buffer.
            let mut on_spots = false;
            let mut cur_role: Option<Role> = None;
            let mut iter = run.into_iter().peekable();
            while let Some(b) = iter.next() {
                let role = b.role;
                let mut range = b.range;
                while let Some(next) = iter.peek() {
                    if next.role == role && next.range.start == range.end {
                        range.end = next.range.end;
                        iter.next();
                    } else {
                        break;
                    }
                }
                let spot = role.spot();
                if spot != on_spots {
                    let buffer = if spot {
                        &self.spot_buffer
                    } else {
                        &self.instances
                    };
                    pass.set_vertex_buffer(0, buffer.slice(..));
                    on_spots = spot;
                }
                if cur_role != Some(role) {
                    pass.set_pipeline(&self.pipelines[role.index()]);
                    cur_role = Some(role);
                }
                pass.draw(0..6, range);
                self.stats.draws += 1;
            }
        }
        let drawn = self.list.len() + spots_drawn;
        self.spot_layout = Some(spots);
        self.rects = rects;
        drawn
    }

    /// The scene's spot groups laid out for `view` (design: render
    /// (#117)): the groups it meets laid out if they are not, and the
    /// instances the spot buffer does not hold yet uploaded.
    fn sync_spots(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        view: &View,
        filter: &Filter,
        filter_mask: u16,
    ) -> SpotLayout {
        let mut layout = self.spot_layout.take().unwrap_or_default();
        layout.sync(scene);
        layout.lay_out_view(scene, view, filter, filter_mask);
        let n = layout.instances.len();
        if n > self.spot_capacity {
            self.spot_capacity = n.next_power_of_two();
            self.spot_buffer = Self::spot_buffer(device, self.spot_capacity);
            layout.uploaded = 0;
        }
        if n > layout.uploaded {
            let new = &layout.instances[layout.uploaded..];
            queue.write_buffer(
                &self.spot_buffer,
                (layout.uploaded * std::mem::size_of::<SpotInstance>()) as u64,
                bytemuck::cast_slice(new),
            );
            self.stats.uploads += 1;
            self.stats.upload_bytes += std::mem::size_of_val(new) as u64;
            layout.uploaded = n;
        }
        layout
    }
}

/// A run of instances sharing a pipeline, with the view rectangle a
/// blending run covers. A [`Role::Spot`] run's range is in the spot buffer.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Batch {
    role: Role,
    range: std::ops::Range<u32>,
    copy: Option<[u32; 4]>,
    /// Union AABB `[x0, y0, x1, y1]` in view pixels for non-spot batches.
    aabb: [u32; 4],
    /// Direct index into `SpotLayout::batches` for spot batches.
    spot_batch: u32,
}

impl Batch {
    #[inline]
    fn item(
        role: Role,
        range: std::ops::Range<u32>,
        copy: Option<[u32; 4]>,
        aabb: [u32; 4],
    ) -> Self {
        Self {
            role,
            range,
            copy,
            aabb,
            spot_batch: 0,
        }
    }

    #[inline]
    fn spot(
        role: Role,
        range: std::ops::Range<u32>,
        copy: Option<[u32; 4]>,
        spot_batch: u32,
    ) -> Self {
        Self {
            role,
            range,
            copy,
            aabb: [0; 4],
            spot_batch,
        }
    }
}

/// Maximum extra copied pixels allowed when coalescing nearby backdrop copy
/// rectangles within one render pass.
const COPY_MERGE_WASTE: u64 = 4096;

/// Maximum active merged candidates scanned while coalescing backdrop copies.
const COPY_MERGE_MAX_CANDIDATES: usize = 128;

/// Maximum candidate comparisons performed per [`coalesce_copies`] call.
const COPY_MERGE_MAX_STEPS: usize = 2048;

/// Deduplicates contained backdrop copy rectangles and coalesces overlapping
/// or nearby small rectangles within [`COPY_MERGE_WASTE`] pixels per merged
/// rectangle, subject to a strict candidate and step budget. Every original
/// pixel remains covered by the resulting copies.
fn coalesce_copies(copies: &mut Vec<[u32; 4]>) {
    copies.retain(|r| r[2] > 0 && r[3] > 0);
    if copies.len() <= 1 {
        return;
    }
    let mut merged: Vec<([u32; 4], u64)> = Vec::with_capacity(copies.len());
    let mut steps_left = COPY_MERGE_MAX_STEPS;
    for &r in copies.iter() {
        let mut cur = (r, 0u64);
        loop {
            if merged.len() >= COPY_MERGE_MAX_CANDIDATES || merged.len() > steps_left {
                merged.push(cur);
                break;
            }
            let mut contained = false;
            let mut best: Option<(usize, [u32; 4], u64)> = None;
            for (idx, &(m, mw)) in merged.iter().enumerate() {
                steps_left -= 1;
                let Some((u, added)) = crate::scene::bounding_rect_with_waste(m, cur.0) else {
                    continue;
                };
                if u == m {
                    contained = true;
                    break;
                }
                if u == cur.0 {
                    best = Some((idx, cur.0, cur.1));
                    break;
                }
                let new_waste = mw.saturating_add(cur.1).saturating_add(added);
                if new_waste <= COPY_MERGE_WASTE && best.is_none_or(|(_, _, bw)| new_waste < bw) {
                    best = Some((idx, u, new_waste));
                }
            }
            if contained {
                break;
            }
            if let Some((idx, u, nw)) = best {
                merged.swap_remove(idx);
                cur = (u, nw);
            } else {
                merged.push(cur);
                break;
            }
        }
    }
    copies.clear();
    copies.extend(merged.into_iter().map(|(r, _)| r));
}

/// Whether two view rectangles (x, y, width, height) meet.
fn meets(a: &[u32; 4], b: &[u32; 4]) -> bool {
    a[0] < b[0] + b[2] && b[0] < a[0] + a[2] && a[1] < b[1] + b[3] && b[1] < a[1] + a[3]
}

/// [`passes_by`] for runs whose instances draw into `rects`, one each.
#[cfg(test)]
fn passes(batches: Vec<Batch>, rects: &[[u32; 4]]) -> Vec<(Vec<[u32; 4]>, Vec<Batch>)> {
    passes_by(batches, |b, c| {
        rects[b.range.start as usize..b.range.end as usize]
            .iter()
            .any(|d| meets(d, c))
    })
}

/// The render passes of a frame's `batches` (`drawn_meets`: whether a
/// run draws a pixel of a view rectangle), each with the backdrop copies
/// taken before it begins.
///
/// A blending run reads the copy of the pixels under it, which must hold
/// what was drawn before it. The copy is taken where the last pass began
/// when nothing drawn since then meets the run's rectangle (the pixels
/// there are the same at both moments), else a new pass begins before the
/// run. So runs that do not meet what was drawn since share one pass break
/// instead of one each (M8 step C4); the first pass, which clears the
/// target, takes no copy. There is always at least one pass.
fn passes_by(
    batches: Vec<Batch>,
    drawn_meets: impl Fn(&Batch, &[u32; 4]) -> bool,
) -> Vec<(Vec<[u32; 4]>, Vec<Batch>)> {
    let mut out: Vec<(Vec<[u32; 4]>, Vec<Batch>)> = vec![(Vec::new(), Vec::new())];
    for b in batches {
        if let Some(c) = b.copy {
            // The runs drawn since the last pass began are the last pass's.
            let last = out.len() - 1;
            if last > 0 && !out[last].1.iter().any(|d| drawn_meets(d, &c)) {
                out[last].0.push(c);
            } else {
                out.push((vec![c], Vec::new()));
            }
        }
        let last = out.len() - 1;
        out[last].1.push(b);
    }
    out
}

/// The spot kinds' codes in the shader (`fs_spot`; design: render (#117)).
const SPOT_OPAQUE: i32 = 0; // design: render (#117)
const SPOT_ADDITIVE: i32 = 1; // design: render (#117)
const SPOT_BLENDED: i32 = 2; // design: render (#117)
const SPOT_FLASH: i32 = 3; // design: render (#117)
const SPOT_WAVE: i32 = 4; // design: render (#117)
const SPOT_STRIKE: i32 = 5; // design: render (#448)
const SPOT_MARKER: i32 = 6; // design: render (#448)

/// A spot's instance: its world pixel, bias, kind code, offset (a blended
/// spot's light-alpha pixel, a wave's source pixel) and paint.
fn spot_instance(s: &Spot) -> SpotInstance {
    let (kind, colour, weights, (dx, dy)) = match s.kind {
        SpotKind::Opaque { colour } => (SPOT_OPAQUE, u32::from(colour), 0u32, (0, 0)),
        SpotKind::Additive { rgb } => (SPOT_ADDITIVE, rgb_word(rgb), 0, (0, 0)),
        SpotKind::Blended {
            rgb,
            line,
            screen,
            alpha_from,
        } => (
            SPOT_BLENDED,
            rgb_word(rgb),
            u32::from(line) | (u32::from(screen) << 16),
            alpha_from,
        ),
        SpotKind::Flash { rgb } => (SPOT_FLASH, rgb_word(rgb), 0, (0, 0)),
        SpotKind::Wave { shift, k } => (SPOT_WAVE, 0, u32::from(k), shift),
        SpotKind::Strike { rgb, alpha } => (SPOT_STRIKE, rgb_word(rgb), u32::from(alpha), (0, 0)),
        SpotKind::Marker {
            colour,
            over_shroud,
        } => (
            SPOT_MARKER,
            u32::from(colour),
            u32::from(over_shroud),
            (0, 0),
        ),
    };
    SpotInstance {
        place: [
            s.x,
            s.y,
            s.bias,
            kind | (i32::from(dx as u8) << 8) | (i32::from(dy as u8) << 16),
        ],
        paint: [colour, weights],
    }
}

impl SpotInstance {
    fn kind(&self) -> i32 {
        self.place[3] & 0xFF
    }

    /// The offset to the pixel a blended spot takes its light-alpha value
    /// from, or a wave its source pixel.
    fn offset(&self) -> (i32, i32) {
        let w = self.place[3];
        ((w << 16) >> 24, (w << 8) >> 24)
    }

    /// Whether the spot reads the target (S-0518 F7 and F8, S-0519 F8); a
    /// blended spot's offset reads the light-alpha values, not the target.
    fn reads(&self) -> bool {
        matches!(self.kind(), SPOT_ADDITIVE | SPOT_BLENDED | SPOT_STRIKE)
    }

    /// Whether the spot draws its pixel in the world rectangle `v` of a
    /// view: inside it, and a wave's pixel not within the view-edge margin
    /// (S-0607 claim 25).
    fn drawn_in(&self, v: &[i32; 4]) -> bool {
        let (x, y) = (self.place[0], self.place[1]);
        let m = if self.kind() == SPOT_WAVE {
            crate::spots::WAVE_MARGIN // spec: S-0607 claim 25
        } else {
            0
        };
        x >= v[0] + m && y >= v[1] + m && x < v[2] - m && y < v[3] - m
    }
}

/// A world rectangle: x0, y0, x1, y1.
type WorldRect = [i32; 4];

/// A world rectangle (x0, y0, x1, y1) widened to hold pixel (x, y).
fn widen(r: &mut Option<[i32; 4]>, x: i32, y: i32) {
    let r = r.get_or_insert([x, y, x + 1, y + 1]);
    r[0] = r[0].min(x);
    r[1] = r[1].min(y);
    r[2] = r[2].max(x + 1);
    r[3] = r[3].max(y + 1);
}

/// Whether two world rectangles (x0, y0, x1, y1) meet.
fn world_meets(a: &[i32; 4], b: &[i32; 4]) -> bool {
    a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
}

/// One run of a spot group's instances in the spot buffer, drawn with one
/// copy of the target before it (design: render (#117)).
#[derive(Clone, Debug)]
struct SpotBatch {
    range: std::ops::Range<u32>,
    /// The world rectangle of its pixels.
    cover: [i32; 4],
    /// The world rectangle of the target pixels it reads.
    reads: Option<[i32; 4]>,
    /// Whether it is a run of a group with a magnetic wave, whose every
    /// spot reads the target at its pixel and its offset.
    split: bool,
    /// Whether it holds a magnetic wave's spot.
    wave: bool,
    /// Whether it is a run of a group of end markers alone, drawn with no
    /// depth test (S-0519 claim 27).
    ignore: bool,
}

/// The last spot at each world pixel of a group being laid out (design:
/// render (#117)): a grid over the group's rectangle, marked by generation
/// so that a new group needs no clearing, or an ordered map for a group
/// spread too thinly for one.
#[derive(Default)]
struct PixelMarks {
    cells: Vec<(u32, u32)>,
    /// The generation of the group being laid out (0 marks nothing).
    generation: u32,
    /// The grid's world corner and width, if the group uses the grid.
    grid: Option<(i32, i32, usize)>,
    map: std::collections::BTreeMap<(i32, i32), u32>,
}

impl PixelMarks {
    /// The most grid cells a group of `n` spots uses (design: render
    /// (#117)): a thick beam's rectangle; a group spread wider uses the map.
    fn grid_limit(n: usize) -> usize {
        (8 * n).max(1 << 18) // design: render (#117)
    }

    /// Starts a group of `n` spots inside world rectangle `r`.
    fn begin(&mut self, r: [i32; 4], n: usize) {
        let (w, h) = (
            i64::from(r[2]) - i64::from(r[0]),
            i64::from(r[3]) - i64::from(r[1]),
        );
        let area = w * h;
        if area > Self::grid_limit(n) as i64 {
            self.grid = None;
            self.map.clear();
            return;
        }
        let area = area as usize;
        if self.cells.len() < area {
            self.cells.resize(area, (0, 0));
        }
        self.generation = self.generation.wrapping_add(1);
        if self.generation == 0 {
            self.cells.fill((0, 0));
            self.generation = 1;
        }
        self.grid = Some((r[0], r[1], w as usize));
    }

    /// What was last marked at pixel (x, y) in this group, if anything.
    fn get(&self, x: i32, y: i32) -> Option<u32> {
        match self.grid {
            Some((x0, y0, w)) => {
                let c = self.cells[(y - y0) as usize * w + (x - x0) as usize];
                (c.0 == self.generation).then_some(c.1)
            }
            None => self.map.get(&(y, x)).copied(),
        }
    }

    fn set(&mut self, x: i32, y: i32, v: u32) {
        match self.grid {
            Some((x0, y0, w)) => {
                self.cells[(y - y0) as usize * w + (x - x0) as usize] = (self.generation, v);
            }
            None => {
                self.map.insert((y, x), v);
            }
        }
    }
}

/// A spot group as the layout last saw it (design: render (#117)).
#[derive(Default)]
struct GroupEntry {
    /// Its spots.
    held: Option<Arc<Vec<Spot>>>,
    /// The world rectangle of its pixels.
    cover: Option<WorldRect>,
    /// Its runs in [`SpotLayout::batches`], once laid out.
    laid: Option<std::ops::Range<usize>>,
}

/// The scene's spot groups laid out in world pixels (design: render
/// (#117)): the instances the spot buffer holds and their runs. A group is
/// laid out once, when a view first meets it, for every view, and kept
/// while the groups' spots stay; a frame draws the runs that meet its
/// view. When a laid-out group's spots change, it is laid out anew after
/// the others as views meet it, and when the runs given up so hold more
/// than half the instances, every group is (design: perf (#552)).
#[derive(Default)]
struct SpotLayout {
    entries: Vec<GroupEntry>,
    instances: Vec<SpotInstance>,
    batches: Vec<SpotBatch>,
    /// How many of `instances` the spot buffer holds.
    uploaded: usize,
    /// How many of `instances` belong to runs given up (design: perf
    /// (#552)).
    dropped: usize,
    marks: PixelMarks,
    /// Each spot's layer in the group being laid out.
    layers: Vec<u32>,
    /// Each layer's spot count, then where its spots go.
    counts: Vec<u32>,
    /// Each layer's rectangles of pixels and of reading spots.
    covers: Vec<(Option<WorldRect>, Option<WorldRect>)>,
    /// The group's instances in layer order.
    sorted: Vec<SpotInstance>,
}

impl SpotLayout {
    /// Takes in the scene's groups: a group whose spots are not those last
    /// seen is held anew, not laid out.
    fn sync(&mut self, scene: &Scene) {
        // design: perf (#552): a laid-out group that changed or left gives up its own runs
        // only; the others keep theirs, and its new runs are laid after them
        let batches = &self.batches;
        let instances_of = |laid: &Option<std::ops::Range<usize>>| {
            laid.as_ref()
                .and_then(|r| Some((batches.get(r.start)?, batches.get(r.end.checked_sub(1)?)?)))
                .map_or(0, |(a, b)| (b.range.end - a.range.start) as usize)
        };
        let mut dropped: usize = self
            .entries
            .iter()
            .skip(scene.spots.len())
            .map(|e| instances_of(&e.laid))
            .sum();
        self.entries.truncate(scene.spots.len());
        self.entries
            .resize_with(scene.spots.len(), GroupEntry::default);
        for (e, g) in self.entries.iter_mut().zip(&scene.spots) {
            // design: perf (#552). Holding a strong reference makes identity
            // an exact test, including across scene changes. A new drawing
            // can have the same pixels. Compare it once and adopt its handle
            // even then, so subsequent frames skip the comparison.
            if e.held
                .as_ref()
                .is_some_and(|held| Arc::ptr_eq(held, &g.spots))
            {
                continue;
            }
            if e.held
                .replace(g.spots.clone())
                .is_some_and(|held| held == g.spots)
            {
                continue;
            }
            dropped += instances_of(&e.laid);
            e.cover = g.spots.iter().fold(None, |mut r, s| {
                widen(&mut r, s.x, s.y);
                r
            });
            e.laid = None;
        }
        self.dropped += dropped;
        // design: perf (#552): once the runs given up hold more than half the instances, every
        // group is laid out anew as views meet it
        if self.dropped * 2 > self.instances.len() {
            self.instances.clear();
            self.batches.clear();
            self.uploaded = 0;
            self.dropped = 0;
            for e in &mut self.entries {
                e.laid = None;
            }
        }
    }

    /// Lays out the groups `filter` shows whose pixels meet `view` and that
    /// are not laid out yet.
    fn lay_out_view(&mut self, scene: &Scene, view: &View, filter: &Filter, filter_mask: u16) {
        let v = world_view(view);
        for (gi, g) in scene.spots.iter().enumerate() {
            let e = &self.entries[gi];
            let Some(cover) = e.cover else {
                continue;
            };
            if e.laid.is_some()
                || !world_meets(&cover, &v)
                || !filter.shows_spots_with_mask(g, filter_mask)
            {
                continue;
            }
            let first = self.batches.len();
            self.marks.begin(cover, g.spots.len());
            if g.spots
                .iter()
                .any(|s| matches!(s.kind, SpotKind::Wave { .. }))
            {
                self.split(&g.spots);
            } else {
                self.layered(&g.spots);
            }
            // design: render (#448): end markers come in groups of their own, drawn with no depth
            // test (S-0519 claim 27)
            let markers = g
                .spots
                .iter()
                .filter(|s| matches!(s.kind, SpotKind::Marker { .. }))
                .count();
            debug_assert!(
                markers == 0 || markers == g.spots.len(),
                "end markers in a group of their own"
            );
            if markers > 0 {
                for b in &mut self.batches[first..] {
                    b.ignore = true;
                }
            }
            self.entries[gi].laid = Some(first..self.batches.len());
        }
    }

    /// Lays out a group with a magnetic wave: runs in group order, a run
    /// ending before a spot at a pixel the run already holds, so that
    /// overlapping spots apply in order as on the CPU
    /// ([`crate::spots::apply`]); a run reads the target at its pixels and
    /// their offsets (S-0607 claim 25).
    fn split(&mut self, spots: &[Spot]) {
        let mut start = self.instances.len();
        let mut first = 0;
        let mut cover: Option<[i32; 4]> = None;
        let mut reads: Option<[i32; 4]> = None;
        let mut wave = false;
        for (k, s) in spots.iter().enumerate() {
            if self
                .marks
                .get(s.x, s.y)
                .is_some_and(|j| j as usize >= first)
            {
                self.close_split(start, cover.take(), reads.take(), wave);
                start = self.instances.len();
                first = k;
                wave = false;
            }
            self.marks.set(s.x, s.y, k as u32);
            let inst = spot_instance(s);
            let (dx, dy) = inst.offset();
            widen(&mut cover, s.x, s.y);
            widen(&mut reads, s.x, s.y);
            widen(&mut reads, s.x + dx, s.y + dy);
            wave |= inst.kind() == SPOT_WAVE;
            self.instances.push(inst);
        }
        self.close_split(start, cover, reads, wave);
    }

    fn close_split(
        &mut self,
        start: usize,
        cover: Option<[i32; 4]>,
        reads: Option<[i32; 4]>,
        wave: bool,
    ) {
        if let Some(cover) = cover {
            self.batches.push(SpotBatch {
                range: start as u32..self.instances.len() as u32,
                cover,
                reads,
                split: true,
                wave,
                ignore: false,
            });
        }
    }

    /// Lays out a group with no magnetic wave, one run a layer (design:
    /// render (#115, #116)).
    ///
    /// A spot that reads the target (additive and blended, S-0518 F7 and
    /// F8) reads the copy taken before its run, which must hold every
    /// earlier spot at its pixel; one that does not (opaque, S-0518 claim
    /// 23; a beam flash, S-0514 claim 25) only replaces the pixel. So the
    /// first spot at a pixel is in layer 0, and a later one in the layer of
    /// the spot before it there, one higher if it reads. The layers are
    /// drawn in turn, each spot after every earlier spot at its pixel, and
    /// within a layer in group order, which the draw keeps; spots read and
    /// write no depth (S-0518 claim 20), so none changes whether another is
    /// drawn. A layer's run reads the pixels of its reading spots, and a
    /// layer without one takes no copy: the pixels are those
    /// [`crate::spots::apply`] gives, with a copy and a pass for each depth
    /// of repetition instead of each repeat.
    fn layered(&mut self, spots: &[Spot]) {
        let start = self.instances.len();
        self.layers.clear();
        self.covers.clear();
        for s in spots {
            let inst = spot_instance(s);
            let layer = self
                .marks
                .get(s.x, s.y)
                .map_or(0, |l| l + u32::from(inst.reads()));
            self.marks.set(s.x, s.y, layer);
            self.layers.push(layer);
            let l = layer as usize;
            if self.covers.len() <= l {
                self.covers.resize(l + 1, (None, None));
            }
            let (cover, reads) = &mut self.covers[l];
            widen(cover, s.x, s.y);
            if inst.reads() {
                widen(reads, s.x, s.y);
            }
            self.instances.push(inst);
        }
        let layers = self.covers.len();
        if layers > 1 {
            // A stable counting sort by layer.
            self.counts.clear();
            self.counts.resize(layers, 0);
            for &l in &self.layers {
                self.counts[l as usize] += 1;
            }
            let mut at = 0;
            for c in &mut self.counts {
                let n = *c;
                *c = at;
                at += n;
            }
            self.sorted.clear();
            self.sorted
                .resize(self.instances.len() - start, SpotInstance::zeroed());
            for (k, inst) in self.instances[start..].iter().enumerate() {
                let slot = &mut self.counts[self.layers[k] as usize];
                self.sorted[*slot as usize] = *inst;
                *slot += 1;
            }
            self.instances[start..].copy_from_slice(&self.sorted);
        }
        // `counts` now holds each layer's end.
        let mut from = start as u32;
        for l in 0..layers {
            let end = if layers > 1 {
                start as u32 + self.counts[l]
            } else {
                self.instances.len() as u32
            };
            // A layer above 0 holds a spot, as every layer up to the top.
            if let (Some(cover), reads) = self.covers[l] {
                self.batches.push(SpotBatch {
                    range: from..end,
                    cover,
                    reads,
                    split: false,
                    wave: false,
                    ignore: false,
                });
            }
            from = end;
        }
    }

    /// Appends the runs of group `gi` that draw a pixel of `view`, with the
    /// view rectangle each reads, as the frame's batches, and gives the
    /// instances they draw. A group whose pixels miss the view is passed
    /// over whole.
    fn push_group(&self, gi: usize, view: &View, batches: &mut Vec<Batch>) -> usize {
        let Some(GroupEntry {
            cover: Some(cover),
            laid: Some(range),
            ..
        }) = self.entries.get(gi)
        else {
            return 0;
        };
        let v = world_view(view);
        if !world_meets(cover, &v) {
            return 0;
        }
        let mut drawn = 0;
        for bi in range.clone() {
            let b = &self.batches[bi];
            if let Some(copy) = self.frame_reads(b, &v) {
                let role = if b.ignore {
                    Role::SpotIgnore
                } else {
                    Role::Spot
                };
                batches.push(Batch::spot(role, b.range.clone(), copy, bi as u32));
                drawn += b.range.len();
            }
        }
        drawn
    }

    /// For run `b` in the view of world rectangle `v`: `None` if it draws
    /// no pixel there, else the view rectangle of the target pixels it
    /// reads there, if any; those of its spots the view holds, as when the
    /// instances were those of the view's spots alone.
    fn frame_reads(&self, b: &SpotBatch, v: &[i32; 4]) -> Option<Option<[u32; 4]>> {
        if !world_meets(&b.cover, v) {
            return None;
        }
        let m = if b.wave {
            crate::spots::WAVE_MARGIN // spec: S-0607 claim 25
        } else {
            0
        };
        let inner = [v[0] + m, v[1] + m, v[2] - m, v[3] - m];
        let to_view = |r: [i32; 4]| {
            let (x0, y0) = (r[0].max(v[0]), r[1].max(v[1]));
            let (x1, y1) = (r[2].min(v[2]), r[3].min(v[3]));
            [
                (x0 - v[0]) as u32,
                (y0 - v[1]) as u32,
                (x1 - x0) as u32,
                (y1 - y0) as u32,
            ]
        };
        let c = &b.cover;
        if c[0] >= inner[0] && c[1] >= inner[1] && c[2] <= inner[2] && c[3] <= inner[3] {
            // Every spot of the run is drawn.
            return Some(b.reads.map(to_view));
        }
        let mut any = false;
        let mut reads = None;
        for s in &self.instances[b.range.start as usize..b.range.end as usize] {
            if !s.drawn_in(v) {
                continue;
            }
            any = true;
            let (x, y) = (s.place[0], s.place[1]);
            if b.split {
                let (dx, dy) = s.offset();
                widen(&mut reads, x, y);
                widen(&mut reads, x + dx, y + dy);
            } else if s.reads() {
                widen(&mut reads, x, y);
            }
        }
        any.then(|| reads.map(to_view))
    }

    /// Whether spot batch `idx` draws a pixel of view rectangle `c` in `view`.
    fn meets_batch(&self, idx: usize, c: &[u32; 4], view: &View) -> bool {
        let Some(b) = self.batches.get(idx) else {
            return false;
        };
        let (ox, oy) = view.origin;
        let cw = [
            ox + c[0] as i32,
            oy + c[1] as i32,
            ox + (c[0] + c[2]) as i32,
            oy + (c[1] + c[3]) as i32,
        ];
        if !world_meets(&b.cover, &cw) {
            return false;
        }
        let v = world_view(view);
        self.instances[b.range.start as usize..b.range.end as usize]
            .iter()
            .any(|s| {
                let (x, y) = (s.place[0], s.place[1]);
                x >= cw[0] && y >= cw[1] && x < cw[2] && y < cw[3] && s.drawn_in(&v)
            })
    }
}

/// The world rectangle (x0, y0, x1, y1) of `view`.
fn world_view(view: &View) -> [i32; 4] {
    let (ox, oy) = view.origin;
    [ox, oy, ox + view.size.0 as i32, oy + view.size.1 as i32]
}

/// Three 8-bit channels in one word, red lowest.
fn rgb_word(c: [u8; 3]) -> u32 {
    u32::from(c[0]) | (u32::from(c[1]) << 8) | (u32::from(c[2]) << 16)
}

impl MapRenderer {
    /// Makes the light-alpha texture hold `alpha` (or 127 everywhere) for
    /// a view of `size`; values under the held tag are the held ones.
    fn set_alpha(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        size: (u32, u32),
        alpha: Option<(&[u8], Option<u64>)>,
    ) {
        // design: render (#151): a buffer of another size than the view is
        // the caller's error, as for compose::Frame::set_light_alpha.
        debug_assert!(
            alpha.is_none_or(|(a, _)| a.len() == size.0 as usize * size.1 as usize),
            "a light-alpha buffer of another size than the view"
        );
        let size = (size.0.max(1), size.1.max(1));
        let n = size.0 as usize * size.1 as usize;
        let alpha = alpha.filter(|(a, _)| a.len() == n);
        let tag = alpha.and_then(|(_, t)| t);
        let alpha = alpha.map(|(a, _)| a);
        if self.alpha.1 != size {
            // design: render (#152): when values follow, the texture is made
            // without the 127 fill and the values are its one write
            let filled = alpha.is_none();
            let t = alpha_texture(device, queue, size, filled);
            if filled {
                // design: render (#152): the texture's first fill is an upload too
                self.stats.uploads += 1;
                self.stats.light_uploads += 1;
                self.stats.upload_bytes += n as u64;
            }
            let backdrop = backdrop_texture(device, size);
            self.bind_group = bind_group(
                device,
                &self.layout,
                &self.view_buffer,
                &self.atlas,
                &self.rows,
                &t,
                &backdrop,
            );
            self.alpha = (t, size);
            self.backdrop = backdrop;
            // Unfilled, the texture holds neither 127 nor any held values:
            // the write below gives it `alpha`.
            self.alpha_default = filled;
            self.alpha_held.clear();
            self.alpha_tag = None;
        }
        let bytes = match alpha {
            Some(_) if !self.alpha_default && tag.is_some() && tag == self.alpha_tag => return,
            Some(a) if !self.alpha_default && self.alpha_held == a => {
                self.alpha_tag = tag;
                return;
            }
            Some(a) => {
                self.alpha_default = false;
                self.alpha_held.clear();
                // Tagged callers track identity via `tag`, so skip duplicating
                // the full view-sized buffer on the CPU.
                if tag.is_none() {
                    self.alpha_held.extend_from_slice(a);
                }
                self.alpha_tag = tag;
                std::borrow::Cow::Borrowed(a)
            }
            None if self.alpha_default => {
                self.alpha_tag = None;
                return;
            }
            None => {
                self.alpha_default = true;
                self.alpha_held.clear();
                self.alpha_tag = None;
                std::borrow::Cow::Owned(vec![crate::light::DEFAULT_LIGHT_ALPHA as u8; n])
            }
        };
        self.stats.uploads += 1;
        self.stats.upload_bytes += bytes.len() as u64;
        self.stats.light_uploads += 1;
        queue.write_texture(
            wgpu::TexelCopyTextureInfo {
                texture: &self.alpha.0,
                mip_level: 0,
                origin: wgpu::Origin3d::ZERO,
                aspect: wgpu::TextureAspect::All,
            },
            &bytes,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(size.0),
                rows_per_image: Some(size.1),
            },
            wgpu::Extent3d {
                width: size.0,
                height: size.1,
                depth_or_array_layers: 1,
            },
        );
    }

    /// Updates a single dirty sub-rectangle `rect` (`[x, y, width, height]`
    /// in view pixels) of the light-alpha texture when it currently holds
    /// `prev_tag` at `size`, advancing its tag to `new_tag`.
    pub fn set_alpha_rect(
        &mut self,
        queue: &wgpu::Queue,
        size: (u32, u32),
        alpha: &[u8],
        rect: [u32; 4],
        prev_tag: u64,
        new_tag: u64,
    ) -> bool {
        self.set_alpha_rects(queue, size, alpha, &[rect], prev_tag, new_tag)
    }

    /// Updates dirty sub-rectangles `rects` (`[x, y, width, height]` in view
    /// pixels) of the light-alpha texture from the view-sized `alpha` buffer
    /// when the texture already holds `prev_tag` at `size`, advancing its tag
    /// to `new_tag`. Returns `false` (leaving the texture and tag unchanged)
    /// when a full upload is required instead.
    pub fn set_alpha_rects(
        &mut self,
        queue: &wgpu::Queue,
        size: (u32, u32),
        alpha: &[u8],
        rects: &[[u32; 4]],
        prev_tag: u64,
        new_tag: u64,
    ) -> bool {
        let size = (size.0.max(1), size.1.max(1));
        if (size.0 as usize).checked_mul(size.1 as usize) != Some(alpha.len())
            || self.alpha.1 != size
            || self.alpha_default
            || self.alpha_tag != Some(prev_tag)
        {
            return false;
        }
        for &[x, y, dw, dh] in rects {
            if dw == 0 || dh == 0 {
                continue;
            }
            if x.checked_add(dw).is_none_or(|end| end > size.0)
                || y.checked_add(dh).is_none_or(|end| end > size.1)
            {
                return false;
            }
        }
        let stride = size.0 as usize;
        for &[x, y, dw, dh] in rects {
            if dw == 0 || dh == 0 {
                continue;
            }
            let bytes: &[u8] = if x == 0 && y == 0 && dw == size.0 && dh == size.1 {
                alpha
            } else {
                let packed_len = dw as usize * dh as usize;
                self.alpha_scratch.clear();
                self.alpha_scratch.reserve(packed_len);
                let x0 = x as usize;
                let w = dw as usize;
                for row in y as usize..(y + dh) as usize {
                    let start = row * stride + x0;
                    self.alpha_scratch
                        .extend_from_slice(&alpha[start..start + w]);
                }
                &self.alpha_scratch
            };
            self.stats.uploads += 1;
            self.stats.upload_bytes += bytes.len() as u64;
            self.stats.light_uploads += 1;
            queue.write_texture(
                wgpu::TexelCopyTextureInfo {
                    texture: &self.alpha.0,
                    mip_level: 0,
                    origin: wgpu::Origin3d { x, y, z: 0 },
                    aspect: wgpu::TextureAspect::All,
                },
                bytes,
                wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    // Tightly packed sub-rect (`dw` bytes per row) for WebGL2 safety.
                    bytes_per_row: Some(dw),
                    rows_per_image: Some(dh),
                },
                wgpu::Extent3d {
                    width: dw,
                    height: dh,
                    depth_or_array_layers: 1,
                },
            );
        }
        self.alpha_held.clear();
        self.alpha_tag = Some(new_tag);
        true
    }
}

/// A light-alpha texture of `size`: 127 everywhere (S-0110 claim 5) when
/// `filled`, else left for the caller to write before it is drawn with
/// (#152).
fn alpha_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: (u32, u32),
    filled: bool,
) -> wgpu::Texture {
    let desc = wgpu::TextureDescriptor {
        label: Some("map light-alpha"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Uint,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    };
    if !filled {
        return device.create_texture(&desc);
    }
    device.create_texture_with_data(
        queue,
        &desc,
        wgpu::util::TextureDataOrder::LayerMajor,
        &vec![crate::light::DEFAULT_LIGHT_ALPHA as u8; size.0 as usize * size.1 as usize],
    )
}

/// The backdrop texture of a view of `size`: a copy of the target's pixels
/// under a translucent item (S-0102 claim 32).
fn backdrop_texture(device: &wgpu::Device, size: (u32, u32)) -> wgpu::Texture {
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map backdrop"),
        size: wgpu::Extent3d {
            width: size.0,
            height: size.1,
            depth_or_array_layers: 1,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    })
}

/// An empty atlas texture of `layers` layers of `side` × `side`.
fn atlas_texture(device: &wgpu::Device, side: u32, layers: u32, copy_src: bool) -> wgpu::Texture {
    let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if copy_src {
        usage |= wgpu::TextureUsages::COPY_SRC;
    }
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map atlas"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::R8Uint,
        usage,
        view_formats: &[],
    })
}

/// Writes a `w` × `h` image of bytes `pixels` into `atlas` at `slot`; an
/// empty or unplaced image writes nothing.
fn write_image(
    queue: &wgpu::Queue,
    atlas: &wgpu::Texture,
    slot: Slot,
    w: u32,
    h: u32,
    pixels: &[u8],
) {
    if w == 0 || h == 0 || !slot.present() {
        return;
    }
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: atlas,
            mip_level: 0,
            origin: wgpu::Origin3d {
                x: slot.x,
                y: slot.y,
                z: slot.layer,
            },
            aspect: wgpu::TextureAspect::All,
        },
        pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(w),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
}

/// The rows per column and the columns of a palette-row texture for `rows`
/// rows whose sides are at most `side` (design: render (#107)): room for
/// half again as many rows, at least 64, so rows appended later are
/// written on their own until the room runs out; `None` past `side ÷ 256`
/// columns of `side` rows.
fn row_layout(rows: usize, side: u32) -> Option<(u32, u32)> {
    let most = (side / 256) as usize * side as usize;
    if most == 0 || rows > most {
        return None;
    }
    let room = (rows + rows / 2).max(64).min(most);
    let per_column = room.min(side as usize) as u32;
    Some((per_column, (room as u32).div_ceil(per_column)))
}

/// The texels of palette row `row`, as the row texture holds them.
fn row_texels(row: &[u16; 256]) -> impl Iterator<Item = u8> + '_ {
    row.iter().flat_map(|&c| {
        let (r, g, b) = expand565(c);
        [r, g, b, 255]
    })
}

/// The palette-row texture of `scene` and its rows per column, with room
/// for rows appended later ([`row_layout`]). Its texels are the bytes the
/// target stores (design: render (#531): never decoded from sRGB, since
/// the pass draws in [`COLOR_FORMAT`] whatever the target's format).
fn rows_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    scene: &Scene,
    side: u32,
) -> Result<(wgpu::Texture, u32), UploadError> {
    let (rows_per_column, columns) = row_layout(scene.rows.len(), side)
        .ok_or_else(|| UploadError("too many palette rows".into()))?;
    let mut row_bytes = vec![0u8; (columns * 256 * rows_per_column * 4) as usize];
    for (r, row) in scene.rows.iter().enumerate() {
        let (col, y) = (r as u32 / rows_per_column, r as u32 % rows_per_column);
        let at = ((y * columns * 256 + col * 256) * 4) as usize;
        for (to, from) in row_bytes[at..at + 256 * 4].iter_mut().zip(row_texels(row)) {
            *to = from;
        }
    }
    let texture = device.create_texture_with_data(
        queue,
        &wgpu::TextureDescriptor {
            label: Some("map rows"),
            size: wgpu::Extent3d {
                width: columns * 256,
                height: rows_per_column,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: COLOR_FORMAT,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        },
        wgpu::util::TextureDataOrder::LayerMajor,
        &row_bytes,
    );
    Ok((texture, rows_per_column))
}

/// The map pass's bind group.
fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view_buffer: &wgpu::Buffer,
    atlas: &wgpu::Texture,
    rows: &wgpu::Texture,
    alpha: &wgpu::Texture,
    backdrop: &wgpu::Texture,
) -> wgpu::BindGroup {
    device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: Some("map"),
        layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: view_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&atlas.create_view(
                    &wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2Array),
                        ..Default::default()
                    },
                )),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(
                    &rows.create_view(&wgpu::TextureViewDescriptor::default()),
                ),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::TextureView(
                    &alpha.create_view(&wgpu::TextureViewDescriptor::default()),
                ),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: wgpu::BindingResource::TextureView(
                    &backdrop.create_view(&wgpu::TextureViewDescriptor::default()),
                ),
            },
        ],
    })
}

/// Creates a colour target of `format` and a depth buffer for a view of
/// `size`. A target of [`COLOR_FORMAT`]'s sRGB form lists [`COLOR_FORMAT`]
/// among its view formats, for the pass to draw through (design: render
/// (#531)). The sRGB form requires [`wgpu::DownlevelFlags::VIEW_FORMATS`].
/// On adapters without it, request [`COLOR_FORMAT`] directly.
pub fn targets(
    device: &wgpu::Device,
    size: (u32, u32),
    format: wgpu::TextureFormat,
) -> (wgpu::Texture, wgpu::Texture) {
    let srgb = [COLOR_FORMAT];
    let views: &[wgpu::TextureFormat] =
        if format != COLOR_FORMAT && format.remove_srgb_suffix() == COLOR_FORMAT {
            &srgb
        } else {
            &[]
        };
    let make = |format, usage, view_formats, label| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some(label),
            size: wgpu::Extent3d {
                width: size.0.max(1),
                height: size.1.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage,
            view_formats,
        })
    };
    (
        make(
            format,
            wgpu::TextureUsages::RENDER_ATTACHMENT
                | wgpu::TextureUsages::TEXTURE_BINDING
                | wgpu::TextureUsages::COPY_SRC,
            views,
            "map colour",
        ),
        make(
            DEPTH_FORMAT,
            wgpu::TextureUsages::RENDER_ATTACHMENT,
            &[],
            "map depth",
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The backdrop copies share pass breaks only where that copies the
    /// same pixels (M8 step C4): a blending run that meets nothing drawn
    /// since the last break takes its copy there; one that meets it, or
    /// any in the first pass, begins a pass of its own.
    #[test]
    fn backdrop_copies_share_breaks_only_where_nothing_changed() {
        let r = |x, y, w, h| [x, y, w, h];
        let aabb = |rc: [u32; 4]| [rc[0], rc[1], rc[0] + rc[2], rc[1] + rc[3]];
        // Instances: 0 opaque over the left, 1 blending on the right, 2
        // blending further right, 3 blending over 0, 4 opaque over 1.
        let rects = [
            r(0, 0, 10, 10),
            r(20, 0, 5, 5),
            r(30, 0, 5, 5),
            r(2, 2, 4, 4),
            r(20, 0, 2, 2),
        ];
        let batches: Vec<Batch> = vec![
            Batch::item(Role::Writer, 0..1, None, aabb(rects[0])),
            Batch::item(Role::BlendReader, 1..2, Some(rects[1]), aabb(rects[1])),
            Batch::item(Role::BlendReader, 2..3, Some(rects[2]), aabb(rects[2])),
            Batch::item(Role::BlendReader, 3..4, Some(rects[3]), aabb(rects[3])),
            Batch::item(Role::Reader, 4..5, None, aabb(rects[4])),
        ];
        let p = passes(batches, &rects);
        // The first pass (it clears) has no copy; 1 begins a pass; 2 shares
        // its break (it does not meet 1); 3 shares it too (it meets only 0,
        // drawn before the break, so the copy holds it); 4 joins the pass.
        assert_eq!(p.len(), 2);
        assert!(p[0].0.is_empty());
        assert_eq!(p[0].1.len(), 1);
        assert_eq!(p[1].0, vec![rects[1], rects[2], rects[3]]);
        assert_eq!(p[1].1.len(), 4);

        // A blending run over a blending run drawn since the break begins
        // a new pass with its own copy.
        let rects = [r(0, 0, 4, 4), r(10, 0, 4, 4), r(12, 2, 4, 4), r(0, 0, 1, 1)];
        let batches: Vec<Batch> = vec![
            Batch::item(Role::Tile, 0..1, None, aabb(rects[0])),
            Batch::item(Role::BlendWriter, 1..2, Some(rects[1]), aabb(rects[1])),
            Batch::item(Role::BlendIgnore, 2..3, Some(rects[2]), aabb(rects[2])),
            Batch::spot(Role::Spot, 3..4, Some(rects[3]), 0),
        ];
        let p = passes(batches, &rects);
        assert_eq!(
            p.iter().map(|(c, _)| c.len()).collect::<Vec<_>>(),
            vec![0, 1, 2]
        );
        assert_eq!(p[2].0, vec![rects[2], rects[3]]);
        // Every run is kept, in order.
        let order: Vec<u32> = p
            .iter()
            .flat_map(|(_, b)| b.iter().map(|b| b.range.start))
            .collect();
        assert_eq!(order, vec![0, 1, 2, 3]);

        // A frame that starts with a blending run, and one with no runs.
        let rects = [r(0, 0, 1, 1)];
        let p = passes(
            vec![Batch::spot(Role::Spot, 0..1, Some(rects[0]), 0)],
            &rects,
        );
        assert_eq!(p.len(), 2);
        assert!(p[0].0.is_empty() && p[0].1.is_empty());
        assert_eq!(p[1].0, vec![rects[0]]);
        assert_eq!(passes(Vec::new(), &[]).len(), 1);
    }

    #[test]
    fn role_index_matches_roles_table() {
        for (i, &role) in ROLES.iter().enumerate() {
            assert_eq!(role.index(), i, "{role:?}");
        }
    }

    #[test]
    fn coalesce_copies_stops_before_a_scan_exceeding_the_budget() {
        // The first 64 disjoint copies use 2016 of 2048 comparisons.
        // Even a duplicate of the first must pass through unchanged once
        // the next scan cannot fit. No containment pass runs at the end.
        let mut copies: Vec<_> = (0..64).map(|i| [100 * i, 100 * i, 10, 10]).collect();
        copies.push(copies[0]);
        let expected = copies.clone();
        coalesce_copies(&mut copies);
        assert_eq!(copies, expected);
    }

    #[test]
    fn coalesce_copies_dedups_and_respects_waste_cap() {
        // Contained and small-waste overlapping rects merge cleanly.
        let mut copies = vec![[10, 10, 40, 40], [20, 20, 10, 10], [35, 20, 30, 30]];
        coalesce_copies(&mut copies);
        assert_eq!(copies, vec![[10, 10, 55, 40]]);

        // Overlapping 200x200 rects offset by (10, 10) add 200 px waste <= 4096 and merge.
        let mut small_overlap = vec![[0, 0, 200, 200], [10, 10, 200, 200]];
        coalesce_copies(&mut small_overlap);
        assert_eq!(small_overlap, vec![[0, 0, 210, 210]]);

        // Overlapping 200x200 rects offset by (50, 50) cover 57,500 px inside a
        // 62,500 px union (5,000 px true waste > 4,096) and must NOT merge.
        let mut big_overlap = vec![[0, 0, 200, 200], [50, 50, 200, 200]];
        coalesce_copies(&mut big_overlap);
        assert_eq!(big_overlap, vec![[0, 0, 200, 200], [50, 50, 200, 200]]);

        // Two far-apart small rects exceed COPY_MERGE_WASTE and stay separate.
        let mut far = vec![[0, 0, 10, 10], [400, 400, 10, 10]];
        coalesce_copies(&mut far);
        assert_eq!(far.len(), 2);

        // Two crossing thin strips have huge union waste and stay separate.
        let mut cross = vec![[0, 250, 500, 2], [250, 0, 2, 500]];
        coalesce_copies(&mut cross);
        assert_eq!(cross.len(), 2);

        // 200 disjoint rects hit the bounded work budget and preserve all rects.
        let expected: Vec<[u32; 4]> = (0..200u32).map(|i| [i * 100, i * 100, 10, 10]).collect();
        let mut many = expected.clone();
        coalesce_copies(&mut many);
        assert_eq!(many, expected);
    }

    #[test]
    fn cell_cull_tracks_primary_tile_depth_and_signed_companion_refs() {
        use crate::compose::SignedImage;
        use crate::scene::{Group, Item};
        use glasnost_fmt::image::IndexedImage;

        let mut s = Scene::default();
        let tile_img = s.add_image(IndexedImage::new(8, 8, vec![1; 64]).unwrap());
        let tile_depth = s.add_image(IndexedImage::new(8, 8, vec![2; 64]).unwrap());
        let unused_img = s.add_image(IndexedImage::new(8, 8, vec![3; 64]).unwrap());
        s.signed
            .push(SignedImage::from_companion_bytes(4, 4, &[1; 16]));
        s.signed
            .push(SignedImage::from_companion_bytes(4, 4, &[2; 16]));
        // Tile using primary image 0 + depth image 1.
        s.items.push(Item {
            image: tile_img,
            x: 0,
            y: 0,
            test: DepthTest::Tile,
            depth: ItemDepth::Tile {
                depth: Some(tile_depth),
                reference_row: 0,
            },
            paint: Paint::Row(0),
            group: Group::Tiles,
            provisional: false,
            object: None,
            stack: None,
        });
        // Profile item using signed companion 0 and an out-of-bounds missing image 99.
        s.items.push(Item {
            image: 99,
            x: 0,
            y: 0,
            test: DepthTest::Writer,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: Some((0, 0, 0)),
            },
            paint: Paint::Row(0),
            group: Group::Buildings,
            provisional: false,
            object: None,
            stack: None,
        });
        // Profile item referencing out-of-bounds missing signed companion 7.
        s.items.push(Item {
            image: tile_img,
            x: 8,
            y: 0,
            test: DepthTest::Reader,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: Some((7, 0, 0)),
            },
            paint: Paint::Row(0),
            group: Group::Buildings,
            provisional: false,
            object: None,
            stack: None,
        });
        s.cell_pass_len = s.items.len();

        let cull = CellCull::new(&s, 1, None);
        assert!(cull.uses_image(tile_img));
        assert!(cull.uses_image(tile_depth));
        assert!(!cull.uses_image(unused_img));
        assert!(!cull.uses_image(50), "unreferenced newly appended image");
        assert!(cull.uses_image(99), "previously missing referenced image");
        assert!(cull.uses_signed(0));
        assert!(!cull.uses_signed(1));
        assert!(!cull.uses_signed(2), "unreferenced newly appended signed");
        assert!(cull.uses_signed(7), "previously missing referenced signed");
    }

    /// Whether no two of `placed` (slot and size) overlap.
    fn apart(placed: &[(Slot, (u32, u32))]) -> bool {
        placed.iter().enumerate().all(|(i, (a, (aw, ah)))| {
            placed[i + 1..].iter().all(|(b, (bw, bh))| {
                a.layer != b.layer
                    || a.x + aw <= b.x
                    || b.x + bw <= a.x
                    || a.y + ah <= b.y
                    || b.y + bh <= a.y
            })
        })
    }

    #[test]
    fn shelf_packing_fits() {
        let sizes = [(10, 10), (5, 12), (10, 10)];
        let (slots, shelves) = pack(&sizes, 16, 8);
        assert!(slots.iter().all(|s| s.present()));
        assert!(shelves.used_layers() >= 2);
        let placed: Vec<_> = slots.into_iter().zip(sizes).collect();
        assert!(apart(&placed));
    }

    #[test]
    fn later_images_go_around_the_packed_ones() {
        let sizes = [(10, 10), (5, 12)];
        let (slots, mut shelves) = pack(&sizes, 16, 8);
        let next = shelves.place(6, 4).unwrap();
        let mut placed: Vec<_> = slots.into_iter().zip(sizes).collect();
        placed.push((next, (6, 4)));
        assert!(apart(&placed));
    }

    /// design: render (#105): shelf heights are classes, at most half again
    /// an image's height.
    #[test]
    fn shelf_classes() {
        let classes: Vec<u32> = [1, 8, 9, 12, 13, 16, 17, 24, 25, 33, 49, 100, 4000]
            .iter()
            .map(|&h| shelf_class(h, 4096))
            .collect();
        assert_eq!(
            classes,
            [8, 8, 12, 12, 16, 16, 24, 24, 32, 48, 64, 128, 4096]
        );
        assert_eq!(shelf_class(40, 40), 40, "never taller than a layer");
    }

    /// design: render (#105): a freed place is used again, spans merge, and
    /// an emptied shelf gives its rows back to its layer.
    #[test]
    fn freed_places_are_used_again() {
        let mut s = Shelves::new(32, 1);
        let a = s.place(10, 8).unwrap();
        let b = s.place(10, 8).unwrap();
        let c = s.place(12, 8).unwrap();
        assert_eq!((a.y, b.y, c.y), (0, 0, 0));
        assert!(
            s.place(4, 8).is_some_and(|d| d.y == 8),
            "the first shelf is full"
        );
        s.free(b, 10);
        s.free(a, 10);
        // The merged span of a and b takes a 20-wide image.
        assert_eq!(
            s.place(20, 7),
            Some(Slot {
                x: 0,
                y: 0,
                layer: 0
            })
        );
        let tall = Shelves::new(32, 1).committed();
        assert_eq!(tall, 0);
        let mut t = Shelves::new(32, 1);
        let x = t.place(32, 32).unwrap();
        assert!(t.place(1, 1).is_none(), "full");
        t.free(x, 32);
        assert_eq!(t.committed(), 0, "the emptied shelf is gone");
        assert!(t.place(32, 24).is_some() && t.place(32, 8).is_some());
    }

    /// design: render (#105): images of mixed heights arriving in turn keep
    /// to their own shelves.
    #[test]
    fn mixed_heights_keep_to_their_classes() {
        let mut s = Shelves::new(256, 4);
        let mut placed = Vec::new();
        for _ in 0..64 {
            for size in [(8, 64), (8, 8)] {
                placed.push((s.place(size.0, size.1).unwrap(), size));
            }
        }
        assert!(apart(&placed));
        assert_eq!(s.committed(), (2 * 64 + 2 * 8) * 256);
    }

    /// design: render (#108): an image wider or taller than an atlas layer
    /// gets no slot and fails nothing; the others are placed as before.
    #[test]
    fn an_image_larger_than_a_layer_gets_no_slot() {
        let (slots, mut shelves) = pack(&[(10, 10), (17, 1), (5, 12), (4, 20), (0, 3)], 16, 8);
        assert!(slots[0].present() && slots[2].present());
        assert_eq!(slots[1], Slot::ABSENT);
        assert_eq!(slots[3], Slot::ABSENT);
        assert_eq!(slots[4], Slot::ABSENT, "an empty image takes no place");
        assert_eq!(shelves.place(17, 1), None);
        assert_eq!(shelves.place(1, 17), None);
        let mut full = Shelves::new(16, 1);
        assert!(full.place(16, 16).is_some());
        assert!(full.place(16, 16).is_none());
    }

    /// design: render (#105): an atlas grows by half again, at least two
    /// layers, up to the device's limit.
    #[test]
    fn grown_layers_follow_the_limit() {
        assert_eq!(grown_layers(2, 256), 4);
        assert_eq!(grown_layers(8, 256), 12);
        assert_eq!(grown_layers(250, 256), 256);
        assert_eq!(grown_layers(256, 256), 256);
    }

    /// design: render (#107): a row texture has room for half again as many
    /// rows, at least 64, in columns of at most `side` rows, up to `side ÷
    /// 256` columns.
    #[test]
    fn row_layouts_leave_room() {
        assert_eq!(row_layout(0, 4096), Some((64, 1)));
        assert_eq!(row_layout(800, 4096), Some((1200, 1)));
        assert_eq!(row_layout(3000, 4096), Some((4096, 2)));
        // At the limit of 16 columns, the room is what is left.
        assert_eq!(row_layout(60000, 4096), Some((4096, 16)));
        assert_eq!(row_layout(65536, 4096), Some((4096, 16)));
        assert_eq!(row_layout(65537, 4096), None);
        assert_eq!(row_layout(1, 255), None);
    }

    #[test]
    fn instance_is_80_bytes() {
        assert_eq!(std::mem::size_of::<Instance>(), 80);
    }

    /// design: render (#117): a spot's instance is 24 bytes and keeps its
    /// kind and signed offset.
    #[test]
    fn spot_instance_is_24_bytes_and_keeps_its_offset() {
        assert_eq!(std::mem::size_of::<SpotInstance>(), 24);
        let wave = spot_instance(&Spot {
            x: -5,
            y: 7,
            bias: -100,
            kind: SpotKind::Wave {
                shift: (-9, 20),
                k: 130,
            },
        });
        assert_eq!(
            (wave.kind(), wave.offset(), wave.paint),
            (SPOT_WAVE, (-9, 20), [0, 130])
        );
        assert!(!wave.reads());
        let blended = spot_instance(&Spot {
            x: 0,
            y: 0,
            bias: 0,
            kind: SpotKind::Blended {
                rgb: [1, 2, 3],
                line: 5,
                screen: 6,
                alpha_from: (127, -128),
            },
        });
        assert_eq!(
            (blended.kind(), blended.offset(), blended.paint),
            (SPOT_BLENDED, (127, -128), [0x030201, 5 | (6 << 16)])
        );
        assert!(blended.reads());
    }
}
