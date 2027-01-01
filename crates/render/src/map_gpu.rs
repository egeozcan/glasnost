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

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use bytemuck::{Pod, Zeroable};
use wgpu::util::DeviceExt;

use crate::compose::{
    ComposeQuirks, DepthTest, Paint, Profile, StatusTint, center_texel, expand565,
};
use crate::scene::{Filter, ItemDepth, Scene, View};
use crate::spots::{Spot, SpotGroup, SpotKind};

/// WGSL source.
pub const SHADER_SOURCE: &str = include_str!("map_gpu.wgsl");

/// Depth format of the map pass.
pub const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

/// Colour format of the map pass target.
pub const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

const NO_IMAGE: u32 = u32::MAX;

/// Presentation-only enhancement options for the GPU map pass.
///
/// All fields default to `false` for exact canonical S-0102/S-0103/S-0104
/// pixel parity.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RenderOptions {
    /// Upload full 24-bit RGB palette rows, interpolate continuously between
    /// adjacent shade rows, and blend translucency/particles/spots without
    /// 5-6-5 truncation.
    pub true_color: bool,
    /// Apply pure-`textureLoad` 2×2 sharp-bilinear filtering on upscaled 1×
    /// indexed sprites and tiles when `render_scale > asset_scale`.
    pub sharp_filter: bool,
    /// Round off the outer corners of additive beams, flashes, bolts and
    /// strike lines when `render_scale > 1`.
    pub hidpi_spots: bool,
}

impl RenderOptions {
    /// Bitmask passed to `ViewUniform::flags`.
    #[inline]
    pub const fn flags(self) -> u32 {
        (self.true_color as u32)
            | ((self.sharp_filter as u32) << 1)
            | ((self.hidpi_spots as u32) << 2)
    }
}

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
    /// Physical pixels per logical view pixel (`1..=4`).
    render_scale: i32,
    /// Presentation flags ([`RenderOptions::flags`]).
    flags: u32,
    /// Physical target dimensions (`size * render_scale`).
    target_size: [i32; 2],
    /// Biome fog RGB in `0..3` and fog strength (`0..=204`) in `3`.
    biome_fog: [u32; 4],
}

/// A spot's instance in the spot buffer (design: render (#117)): 24 bytes
/// instead of an [`Instance`]'s 80, in world pixels, so that it holds for
/// every view.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
struct SpotInstance {
    /// World x, world y, depth bias, and the kind in bits 0 to 7 with the
    /// offset's x and y as signed bytes in bits 8 to 15 and 16 to 23, and
    /// the corners no other spot of the group touches in bits 24 to 27
    /// ([`SpotLayout::open_corners`]).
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

/// Normalizes a device's array-layer cap on GL/WebGL2: `wgpu-hal` infers a
/// cube texture for square textures whose layer count is a multiple of 6, so
/// avoid any multiple of 6 as the ceiling.
fn safe_max_layers(max_layers: u32, gl: bool) -> u32 {
    let m = max_layers.max(1);
    if gl && m >= 6 && m.is_multiple_of(6) {
        m - 1
    } else {
        m
    }
}

/// Clamps a requested layer count to `[2, max_layers]` and avoids multiples of
/// 6 on GL/WebGL2 (square textures with `layers % 6 == 0` trigger cube-texture
/// inference in `wgpu-hal`'s GLES backend).
fn safe_layers(wanted: u32, max_layers: u32, gl: bool) -> u32 {
    let mut l = wanted.min(max_layers).max(2);
    if gl && l.is_multiple_of(6) {
        if l < max_layers {
            l += 1;
        } else {
            l = l.saturating_sub(1).max(2);
        }
    }
    l
}

/// [`grown_layers`] adjusted to never return a multiple of 6 on GL/WebGL2.
fn grown_layers_for(layers: u32, max_layers: u32, gl: bool) -> u32 {
    let g = grown_layers(layers, max_layers);
    if !gl || !g.is_multiple_of(6) {
        return g;
    }
    if g < max_layers {
        g + 1
    } else if g - 1 > layers {
        g - 1
    } else {
        layers
    }
}

/// Plans the array layer count for an atlas that packed into `packed_layers`
/// layers of `layer_bytes` bytes each, trying with spare capacity first and
/// retrying with zero spare if budget is tight.
///
/// Used identically across `preflight_new`, `preflight_scene`,
/// `MapRenderer::with_side_and_budgets`, and `MapRenderer::grow`.
pub(crate) fn plan_atlas_layers(
    packed_layers: u32,
    max_layers: u32,
    gl_backend: bool,
    layer_bytes: u64,
    remaining_budget: u64,
) -> Option<u32> {
    if packed_layers > max_layers {
        return None;
    }
    let spare = (packed_layers / 2).max(SPARE_LAYERS);
    let with_spare = safe_layers(packed_layers.saturating_add(spare), max_layers, gl_backend);
    if with_spare >= packed_layers
        && u64::from(with_spare).saturating_mul(layer_bytes) <= remaining_budget
    {
        return Some(with_spare);
    }
    let no_spare = safe_layers(packed_layers.max(2), max_layers, gl_backend);
    if no_spare >= packed_layers
        && u64::from(no_spare).saturating_mul(layer_bytes) <= remaining_budget
    {
        return Some(no_spare);
    }
    None
}

/// Shared in-flight retired GPU atlas byte counters across renderer rebuilds,
/// decremented when `queue.on_submitted_work_done` fires.
///
/// Also tracks a monotonic `completed_epoch` and optional wakeup callback so
/// callers can detect retirement completion without busy-polling.
pub struct RetiredAtlasBytes {
    /// In-flight retired `Rgba8Uint` direct-colour atlas bytes.
    pub rgba: AtomicU64,
    /// In-flight retired `R8Uint` indexed atlas bytes.
    pub indexed: AtomicU64,
    /// Monotonic counter incremented every time a retired GPU allocation
    /// finishes via `queue.on_submitted_work_done`.
    pub completed_epoch: AtomicU64,
    /// Optional wakeup callback invoked when a retired allocation finishes.
    wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

impl RetiredAtlasBytes {
    /// Creates zeroed retired byte counters.
    pub fn new() -> Self {
        Self {
            rgba: AtomicU64::new(0),
            indexed: AtomicU64::new(0),
            completed_epoch: AtomicU64::new(0),
            wake: Mutex::new(None),
        }
    }

    /// Current in-flight retired `Rgba8Uint` atlas bytes.
    pub fn rgba_bytes(&self) -> u64 {
        self.rgba.load(Ordering::Relaxed)
    }

    /// Current in-flight retired `R8Uint` indexed atlas bytes.
    pub fn indexed_bytes(&self) -> u64 {
        self.indexed.load(Ordering::Relaxed)
    }

    /// Total in-flight retired bytes across both atlases.
    pub fn total_bytes(&self) -> u64 {
        self.rgba_bytes().saturating_add(self.indexed_bytes())
    }

    /// Current monotonic completion epoch.
    pub fn completed_epoch(&self) -> u64 {
        self.completed_epoch.load(Ordering::Acquire)
    }

    /// Installs or clears an optional wakeup callback invoked when a retired
    /// allocation finishes on the GPU queue.
    pub fn set_wake_callback(&self, cb: Option<Arc<dyn Fn() + Send + Sync>>) {
        if let Ok(mut slot) = self.wake.lock() {
            *slot = cb;
        }
    }

    /// Charge an allocation until its queue completes. Register the returned
    /// one-shot callback with `Queue::on_submitted_work_done`.
    #[must_use = "register the returned retirement callback with the queue"]
    pub fn begin_retire(
        self: &Arc<Self>,
        rgba_bytes: u64,
        indexed_bytes: u64,
    ) -> impl FnOnce() + Send + Sync + 'static + use<> {
        if rgba_bytes > 0 {
            self.rgba.fetch_add(rgba_bytes, Ordering::Relaxed);
        }
        if indexed_bytes > 0 {
            self.indexed.fetch_add(indexed_bytes, Ordering::Relaxed);
        }
        let counter = Arc::clone(self);
        move || counter.finish_retire(rgba_bytes, indexed_bytes)
    }

    fn finish_retire(&self, rgba_bytes: u64, indexed_bytes: u64) {
        if rgba_bytes > 0 {
            self.rgba.fetch_sub(rgba_bytes, Ordering::Relaxed);
        }
        if indexed_bytes > 0 {
            self.indexed.fetch_sub(indexed_bytes, Ordering::Relaxed);
        }
        self.completed_epoch.fetch_add(1, Ordering::Release);
        let cb = self.wake.lock().ok().and_then(|g| g.clone());
        if let Some(cb) = cb {
            cb();
        }
    }
}

impl Default for RetiredAtlasBytes {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for RetiredAtlasBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RetiredAtlasBytes")
            .field("rgba", &self.rgba_bytes())
            .field("indexed", &self.indexed_bytes())
            .field("completed_epoch", &self.completed_epoch())
            .finish()
    }
}

/// Structured failure reason returned by [`MapRenderer::preflight_new`] and
/// [`MapRenderer::preflight_scene`] when a scene cannot fit within GPU atlas
/// budgets or device layer limits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AtlasCapacityError {
    /// Whether the scene fits cold (with zero active and zero retired bytes),
    /// meaning the shortage is transient while live or retired bytes drain.
    pub transient_in_flight: bool,
    /// Whether retiring the current renderer's live atlas(es) before
    /// rebuilding is needed to reclaim budget.
    pub needs_live_retire: bool,
    /// Whether the `Rgba8Uint` direct-colour atlas exceeded its budget or
    /// layer limit.
    pub rgba_overflow: bool,
    /// Whether the `R8Uint` indexed atlas exceeded its budget or layer limit.
    pub indexed_overflow: bool,
}

impl std::fmt::Display for AtlasCapacityError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "atlas capacity exceeded (rgba={}, indexed={}, transient={}, retire_live={})",
            self.rgba_overflow,
            self.indexed_overflow,
            self.transient_in_flight,
            self.needs_live_retire
        )
    }
}

impl std::error::Error for AtlasCapacityError {}

/// Default GPU byte budget for the `Rgba8Uint` direct-colour map atlas.
#[cfg(not(target_arch = "wasm32"))]
pub const DEFAULT_RGBA_ATLAS_BUDGET: u64 = 256 * 1024 * 1024;

/// Default GPU byte budget for the `Rgba8Uint` direct-colour map atlas on web.
#[cfg(target_arch = "wasm32")]
pub const DEFAULT_RGBA_ATLAS_BUDGET: u64 = 96 * 1024 * 1024;

const WEBGL_RGBA_ATLAS_BUDGET: u64 = 96 * 1024 * 1024;

/// Default GPU byte budget for the `R8Uint` indexed map atlas.
#[cfg(not(target_arch = "wasm32"))]
pub const DEFAULT_INDEXED_ATLAS_BUDGET: u64 = 64 * 1024 * 1024;

/// Default GPU byte budget for the `R8Uint` indexed map atlas on web.
#[cfg(target_arch = "wasm32")]
pub const DEFAULT_INDEXED_ATLAS_BUDGET: u64 = 32 * 1024 * 1024;

const WEBGL_INDEXED_ATLAS_BUDGET: u64 = 32 * 1024 * 1024;

/// GPU byte budget of the direct-colour map atlas on `device`: the web's on
/// any OpenGL backend, native ones included.
fn rgba_atlas_budget(device: &wgpu::Device) -> u64 {
    if matches!(device.adapter_info().backend, wgpu::Backend::Gl) {
        WEBGL_RGBA_ATLAS_BUDGET
    } else {
        DEFAULT_RGBA_ATLAS_BUDGET
    }
}

/// GPU byte budget of the indexed map atlas on `device`: the web's on any
/// OpenGL backend, native ones included.
fn indexed_atlas_budget(device: &wgpu::Device) -> u64 {
    if matches!(device.adapter_info().backend, wgpu::Backend::Gl) {
        WEBGL_INDEXED_ATLAS_BUDGET
    } else {
        DEFAULT_INDEXED_ATLAS_BUDGET
    }
}

/// Bytes consumed by a square `Rgba8Uint` 2D array texture.
fn rgba_atlas_bytes(side: u32, layers: u32) -> u64 {
    u64::from(side) * u64::from(side) * u64::from(layers) * 4
}

/// Bytes consumed by a square `R8Uint` 2D array texture.
fn indexed_atlas_bytes_for(side: u32, layers: u32) -> u64 {
    u64::from(side) * u64::from(side) * u64::from(layers)
}

/// Planned cold layout of both atlases produced by [`plan_cold_scene`].
struct ColdPlan {
    rgba_dummy: bool,
    rgba_side: u32,
    rgba_layers: u32,
    rgba_shelves: Shelves,
    rgba_slots: BTreeMap<u32, RgbaResident>,
    slots: Vec<Slot>,
    signed_slots: Vec<Slot>,
    sizes: Vec<(u32, u32)>,
    logical_sizes: Vec<(u32, u32)>,
    shelves: Shelves,
    layers: u32,
}

/// Pure cold atlas planner shared by [`MapRenderer::with_side_and_budgets`],
/// [`MapRenderer::preflight_new_with_budgets`], and [`MapRenderer::preflight_scene`].
#[allow(clippy::too_many_arguments)]
fn plan_cold_scene(
    scene: &Scene,
    side: u32,
    max_layers: u32,
    gl_backend: bool,
    render_scale: u32,
    rgba_budget: u64,
    indexed_budget: u64,
    in_flight_rgba: u64,
    in_flight_indexed: u64,
) -> Result<ColdPlan, (bool, bool)> {
    let render_scale = render_scale.clamp(1, 4);
    let rgba_ids: Vec<u32> = scene
        .colours
        .keys()
        .copied()
        .filter(|&id| {
            scene
                .images
                .get(id as usize)
                .is_some_and(|i| i.width() > 0 && i.height() > 0)
        })
        .collect();

    let mut rgba_overflow = false;
    let rem_rgba = rgba_budget.saturating_sub(in_flight_rgba);
    let (rgba_dummy, rgba_side, rgba_layers, rgba_shelves, rgba_slots) = if rgba_ids.is_empty() {
        (true, 1, 2, Shelves::new(1, 2), BTreeMap::new())
    } else {
        let mut chosen = None;
        let mut caps = vec![4u8];
        for c in (1..=render_scale as u8).rev() {
            if !caps.contains(&c) {
                caps.push(c);
            }
        }
        'search: for &cap in &caps {
            let mut planned = Vec::with_capacity(rgba_ids.len());
            let mut max_dim = 1u32;
            let mut ok = true;
            for &id in &rgba_ids {
                let Some(res) = desired_rgba_resident(scene, id, side, cap) else {
                    ok = false;
                    break;
                };
                // If reduced, cap at `render_scale` so CPU/GPU parity holds at S=1.
                let res = if res.3 && res.2 > render_scale as u8 {
                    match desired_rgba_resident(scene, id, side, render_scale as u8) {
                        Some(r) => r,
                        None => {
                            ok = false;
                            break;
                        }
                    }
                } else {
                    res
                };
                max_dim = max_dim.max(res.0).max(res.1);
                planned.push((id, res));
            }
            if !ok {
                continue;
            }
            let candidate_sides = candidate_rgba_sides(max_dim, side);
            for &cside in &candidate_sides {
                let rect_sizes: Vec<(u32, u32)> =
                    planned.iter().map(|&(_, (w, h, _, _))| (w, h)).collect();
                let (rslots, mut rshelves) = pack(&rect_sizes, cside, max_layers);
                if rslots.iter().any(|s| !s.present()) {
                    continue;
                }
                let used = rshelves.used_layers();
                let layer_bytes = rgba_atlas_bytes(cside, 1);
                if let Some(layers) =
                    plan_atlas_layers(used, max_layers, gl_backend, layer_bytes, rem_rgba)
                {
                    rshelves.set_layers(layers);
                    let mut map = BTreeMap::new();
                    for ((id, (w, h, rs, reduced)), slot) in planned.into_iter().zip(rslots) {
                        map.insert(
                            id,
                            RgbaResident {
                                slot,
                                tex_size: (w, h),
                                scale: rs,
                                reduced,
                            },
                        );
                    }
                    chosen = Some((cside, layers, rshelves, map));
                    break 'search;
                }
            }
        }
        if let Some((rside, rlayers, rshelves, rmap)) = chosen {
            (false, rside, rlayers, rshelves, rmap)
        } else {
            rgba_overflow = true;
            (true, 1, 2, Shelves::new(1, 2), BTreeMap::new())
        }
    };

    // Indexed images, RGBA coverage planes (at their resident size), and
    // signed companion depth images. Colour companion indices (`id + 1`)
    // stay `(0, 0)` so `signed_slots` splits cleanly at `scene.images.len()`.
    let mut sizes: Vec<(u32, u32)> = Vec::with_capacity(scene.images.len() + scene.signed.len());
    let mut logical_sizes: Vec<(u32, u32)> = Vec::with_capacity(scene.images.len());
    for (i, img) in scene.images.iter().enumerate() {
        if is_colour_companion(scene, i) {
            sizes.push((0, 0));
            logical_sizes.push((0, 0));
        } else if let Some(res) = rgba_slots.get(&(i as u32)) {
            sizes.push(res.tex_size);
            logical_sizes.push(scene.logical_size(i as u32));
        } else if rgba_overflow && scene.is_rgba(i as u32) {
            // Still evaluate indexed capacity using minimal 1× coverage dimensions.
            let cov = desired_rgba_resident(scene, i as u32, side, 1)
                .map_or((img.width(), img.height()), |r| (r.0, r.1));
            sizes.push(cov);
            logical_sizes.push(scene.logical_size(i as u32));
        } else {
            sizes.push((img.width(), img.height()));
            logical_sizes.push(scene.logical_size(i as u32));
        }
    }
    sizes.extend(scene.signed.iter().map(|i| (i.width, i.height)));

    let (mut slots, mut shelves) = pack(&sizes, side, max_layers);
    let unplaced = sizes
        .iter()
        .zip(&slots)
        .filter(|&(&(w, h), s)| w > 0 && h > 0 && !too_large(w, h, side) && !s.present())
        .count();
    let rgba_cov_unplaced = rgba_ids.iter().any(|&id| !slots[id as usize].present());
    let used = shelves.used_layers();
    let rem_indexed = indexed_budget.saturating_sub(in_flight_indexed);
    let indexed_layer_bytes = indexed_atlas_bytes_for(side, 1);
    let planned_layers = plan_atlas_layers(
        used,
        max_layers,
        gl_backend,
        indexed_layer_bytes,
        rem_indexed,
    );
    let indexed_overflow = unplaced > 0 || rgba_cov_unplaced || planned_layers.is_none();

    if rgba_overflow || indexed_overflow {
        return Err((rgba_overflow, indexed_overflow));
    }

    let layers = planned_layers.expect("checked above");
    shelves.set_layers(layers);
    let signed_slots = slots.split_off(scene.images.len());
    sizes.truncate(scene.images.len());

    Ok(ColdPlan {
        rgba_dummy,
        rgba_side,
        rgba_layers,
        rgba_shelves,
        rgba_slots,
        slots,
        signed_slots,
        sizes,
        logical_sizes,
        shelves,
        layers,
    })
}

/// Pure CPU simulation of [`MapRenderer::sync_images`] used by
/// [`MapRenderer::preflight_scene`] to check incremental capacity without
/// allocating GPU resources or mutating the live renderer.
struct SimAtlases {
    shelves: Shelves,
    slots: Vec<Slot>,
    sizes: Vec<(u32, u32)>,
    atlas_layers: u32,
    rgba_dummy: bool,
    rgba_side: u32,
    rgba_max_side: u32,
    rgba_layers: u32,
    rgba_shelves: Shelves,
    rgba_slots: BTreeMap<u32, RgbaResident>,
    render_scale: u32,
    max_layers: u32,
    gl_backend: bool,
    rgba_budget: u64,
    indexed_budget: u64,
    retired_rgba: u64,
    retired_indexed: u64,
}

impl SimAtlases {
    fn active_rgba_bytes(&self) -> u64 {
        if self.rgba_dummy {
            0
        } else {
            rgba_atlas_bytes(self.rgba_side, self.rgba_layers)
        }
    }

    fn indexed_atlas_bytes(&self) -> u64 {
        indexed_atlas_bytes_for(self.shelves.side, self.atlas_layers)
    }

    fn rem_rgba(&self) -> u64 {
        self.rgba_budget
            .saturating_sub(self.active_rgba_bytes().saturating_add(self.retired_rgba))
    }

    fn rem_indexed(&self) -> u64 {
        self.indexed_budget.saturating_sub(
            self.indexed_atlas_bytes()
                .saturating_add(self.retired_indexed),
        )
    }

    fn place_indexed(&mut self, (w, h): (u32, u32)) -> Result<Slot, (bool, bool)> {
        let side = self.shelves.side;
        if w == 0 || h == 0 || too_large(w, h, side) {
            return Ok(Slot::ABSENT);
        }
        loop {
            if let Some(slot) = self.shelves.place(w, h) {
                return Ok(slot);
            }
            let old_bytes = self.indexed_atlas_bytes();
            let layer_bytes = indexed_atlas_bytes_for(side, 1);
            let remaining = self.rem_indexed();
            let grown = grown_layers_for(self.atlas_layers, self.max_layers, self.gl_backend);
            let layers = if grown > self.atlas_layers
                && u64::from(grown).saturating_mul(layer_bytes) <= remaining
            {
                grown
            } else if let Some(tight) = plan_atlas_layers(
                self.atlas_layers.saturating_add(1),
                self.max_layers,
                self.gl_backend,
                layer_bytes,
                remaining,
            ) && tight > self.atlas_layers
            {
                tight
            } else {
                return Err((false, true));
            };
            self.retired_indexed = self.retired_indexed.saturating_add(old_bytes);
            self.atlas_layers = layers;
            self.shelves.set_layers(layers);
        }
    }

    fn prune_empty_rgba_residents(&mut self, scene: &Scene) {
        let empty_ids: Vec<u32> = self
            .rgba_slots
            .keys()
            .copied()
            .filter(|&id| {
                scene
                    .images
                    .get(id as usize)
                    .is_none_or(|img| img.width() == 0 || img.height() == 0)
            })
            .collect();
        for id in empty_ids {
            if let Some(old_rgba) = self.rgba_slots.remove(&id)
                && old_rgba.slot.present()
                && !self.rgba_dummy
            {
                self.rgba_shelves.free(old_rgba.slot, old_rgba.tex_size.0);
            }
            let i = id as usize;
            if let Some(&old_cov) = self.slots.get(i)
                && old_cov.present()
            {
                self.shelves.free(old_cov, self.sizes[i].0);
                self.slots[i] = Slot::ABSENT;
                self.sizes[i] = (0, 0);
            }
        }
    }

    fn promote_rgba_dummy(
        &mut self,
        scene: &Scene,
        id: u32,
        initial: (u32, u32, u8, bool),
    ) -> Result<(), (bool, bool)> {
        let (mut rw, mut rh, mut rs, mut reduced) = initial;
        let layers = safe_layers(2, self.max_layers, self.gl_backend);
        let mut chosen_side = None;
        loop {
            let max_dim = rw.max(rh);
            let min_pow2 = max_dim.next_power_of_two().min(self.rgba_max_side);
            let preferred = min_pow2.max(1024u32.min(self.rgba_max_side));
            let rem = self.rem_rgba();
            for cside in [preferred, min_pow2] {
                if cside >= max_dim && rgba_atlas_bytes(cside, layers) <= rem {
                    chosen_side = Some(cside);
                    break;
                }
            }
            if chosen_side.is_some() {
                break;
            }
            let next_cap = if rs > self.render_scale as u8 {
                self.render_scale as u8
            } else {
                rs.saturating_sub(1)
            };
            if next_cap == 0 {
                break;
            }
            let Some((nw, nh, nrs, nred)) =
                desired_rgba_resident(scene, id, self.rgba_max_side, next_cap)
            else {
                break;
            };
            (rw, rh, rs, reduced) = (nw, nh, nrs, nred);
        }
        let Some(side) = chosen_side else {
            return Err((true, false));
        };
        let mut shelves = Shelves::new(side, layers);
        let Some(rgba_slot) = shelves.place(rw, rh) else {
            return Err((true, false));
        };
        let cov_slot = self.place_indexed((rw, rh))?;
        if !cov_slot.present() {
            return Err((false, true));
        }
        self.rgba_dummy = false;
        self.rgba_side = side;
        self.rgba_layers = layers;
        self.rgba_shelves = shelves;
        self.slots[id as usize] = cov_slot;
        self.sizes[id as usize] = (rw, rh);
        self.rgba_slots.insert(
            id,
            RgbaResident {
                slot: rgba_slot,
                tex_size: (rw, rh),
                scale: rs,
                reduced,
            },
        );
        Ok(())
    }

    fn try_place_or_grow_rgba(&mut self, scene: &Scene, (w, h): (u32, u32)) -> Option<Slot> {
        if w <= self.rgba_side && h <= self.rgba_side {
            if let Some(slot) = self.rgba_shelves.place(w, h) {
                return Some(slot);
            }
            let remaining = self.rem_rgba();
            let layer_bytes = rgba_atlas_bytes(self.rgba_side, 1);
            let grown = grown_layers_for(self.rgba_layers, self.max_layers, self.gl_backend);
            let next_layers = if grown > self.rgba_layers
                && u64::from(grown).saturating_mul(layer_bytes) <= remaining
            {
                Some(grown)
            } else {
                plan_atlas_layers(
                    self.rgba_layers.saturating_add(1),
                    self.max_layers,
                    self.gl_backend,
                    layer_bytes,
                    remaining,
                )
                .filter(|&l| l > self.rgba_layers)
            };
            if let Some(next_layers) = next_layers {
                self.retired_rgba = self.retired_rgba.saturating_add(self.active_rgba_bytes());
                self.rgba_layers = next_layers;
                self.rgba_shelves.set_layers(next_layers);
                return self.rgba_shelves.place(w, h);
            }
            return None;
        }
        let need_side = w.max(h).next_power_of_two().min(self.rgba_max_side);
        if need_side < w.max(h) {
            return None;
        }
        let entries: Vec<(u32, RgbaResident)> = self
            .rgba_slots
            .iter()
            .filter(|&(&id, &r)| r.slot.present() && rgba_resident_valid(scene, id, r))
            .map(|(&id, &r)| (id, r))
            .collect();
        let rect_sizes: Vec<(u32, u32)> = entries.iter().map(|(_, r)| r.tex_size).collect();
        let (rslots, mut shelves) = pack(&rect_sizes, need_side, self.max_layers);
        if rslots.iter().any(|s| !s.present()) {
            return None;
        }
        let incoming_slot = shelves.place(w, h)?;
        let used = shelves.used_layers();
        let next_layers = plan_atlas_layers(
            used,
            self.max_layers,
            self.gl_backend,
            rgba_atlas_bytes(need_side, 1),
            self.rem_rgba(),
        )?;
        shelves.set_layers(next_layers);
        let mut updated = BTreeMap::new();
        for ((id, mut res), slot) in entries.into_iter().zip(rslots) {
            res.slot = slot;
            updated.insert(id, res);
        }
        for &id in self.rgba_slots.keys() {
            if !updated.contains_key(&id) {
                let i = id as usize;
                if let Some(&old_cov) = self.slots.get(i)
                    && old_cov.present()
                {
                    self.shelves.free(old_cov, self.sizes[i].0);
                    self.slots[i] = Slot::ABSENT;
                    self.sizes[i] = (0, 0);
                }
            }
        }
        self.retired_rgba = self.retired_rgba.saturating_add(self.active_rgba_bytes());
        self.rgba_slots = updated;
        self.rgba_shelves = shelves;
        self.rgba_side = need_side;
        self.rgba_layers = next_layers;
        Some(incoming_slot)
    }

    fn repack_rgba_in_place(&mut self, scene: &Scene, incoming: u32) -> Result<bool, (bool, bool)> {
        self.prune_empty_rgba_residents(scene);
        let mut all_ids: Vec<u32> = self.rgba_slots.keys().copied().collect();
        if !all_ids.contains(&incoming)
            && scene
                .images
                .get(incoming as usize)
                .is_some_and(|img| img.width() > 0 && img.height() > 0)
        {
            all_ids.push(incoming);
        }
        if all_ids.is_empty() {
            return Ok(true);
        }
        let max_cap = (self.render_scale as u8).clamp(1, 4);
        for cap in (1..=max_cap).rev() {
            let mut planned = Vec::with_capacity(all_ids.len());
            let mut ok = true;
            for &id in &all_ids {
                let Some(res) = desired_rgba_resident(scene, id, self.rgba_side, cap) else {
                    ok = false;
                    break;
                };
                planned.push((id, res));
            }
            if !ok {
                continue;
            }
            let rect_sizes: Vec<(u32, u32)> =
                planned.iter().map(|&(_, (w, h, _, _))| (w, h)).collect();
            let (rslots, mut shelves) = pack(&rect_sizes, self.rgba_side, self.rgba_layers);
            if rslots.iter().any(|s| !s.present()) {
                continue;
            }
            shelves.set_layers(self.rgba_layers);
            for &id in &all_ids {
                let old_cov = self.slots[id as usize];
                if old_cov.present() {
                    self.shelves.free(old_cov, self.sizes[id as usize].0);
                }
                self.slots[id as usize] = Slot::ABSENT;
                self.sizes[id as usize] = (0, 0);
            }
            self.rgba_shelves = shelves;
            self.rgba_slots.clear();
            for ((id, (rw, rh, rs, reduced)), rgba_slot) in planned.into_iter().zip(rslots) {
                let cov_slot = self.place_indexed((rw, rh))?;
                if !cov_slot.present() {
                    return Err((false, true));
                }
                let res = RgbaResident {
                    slot: rgba_slot,
                    tex_size: (rw, rh),
                    scale: rs,
                    reduced,
                };
                self.slots[id as usize] = cov_slot;
                self.sizes[id as usize] = (rw, rh);
                self.rgba_slots.insert(id, res);
            }
            return Ok(true);
        }
        Ok(false)
    }

    fn repack_rgba_fresh(&mut self, scene: &Scene, incoming: u32) -> Result<(), (bool, bool)> {
        self.prune_empty_rgba_residents(scene);
        let mut all_ids: Vec<u32> = self.rgba_slots.keys().copied().collect();
        if !all_ids.contains(&incoming)
            && scene
                .images
                .get(incoming as usize)
                .is_some_and(|img| img.width() > 0 && img.height() > 0)
        {
            all_ids.push(incoming);
        }
        if all_ids.is_empty() {
            return Ok(());
        }
        let mut planned = Vec::with_capacity(all_ids.len());
        let mut max_dim = 1u32;
        for &id in &all_ids {
            let Some(res) = desired_rgba_resident(scene, id, self.rgba_max_side, 1) else {
                return Err((true, false));
            };
            max_dim = max_dim.max(res.0).max(res.1);
            planned.push((id, res));
        }
        let candidate_sides = candidate_rgba_sides(max_dim, self.rgba_max_side);
        let rem = self.rem_rgba();
        let mut chosen = None;
        for &cside in &candidate_sides {
            if cside < max_dim {
                continue;
            }
            let rect_sizes: Vec<(u32, u32)> =
                planned.iter().map(|&(_, (w, h, _, _))| (w, h)).collect();
            let (rslots, mut shelves) = pack(&rect_sizes, cside, self.max_layers);
            if rslots.iter().any(|s| !s.present()) {
                continue;
            }
            if let Some(layers) = plan_atlas_layers(
                shelves.used_layers(),
                self.max_layers,
                self.gl_backend,
                rgba_atlas_bytes(cside, 1),
                rem,
            ) {
                shelves.set_layers(layers);
                chosen = Some((cside, layers, shelves, rslots));
                break;
            }
        }
        let Some((side, layers, shelves, rslots)) = chosen else {
            return Err((true, false));
        };
        for &id in &all_ids {
            let old_cov = self.slots[id as usize];
            if old_cov.present() {
                self.shelves.free(old_cov, self.sizes[id as usize].0);
            }
            self.slots[id as usize] = Slot::ABSENT;
            self.sizes[id as usize] = (0, 0);
        }
        self.retired_rgba = self.retired_rgba.saturating_add(self.active_rgba_bytes());
        self.rgba_side = side;
        self.rgba_layers = layers;
        self.rgba_shelves = shelves;
        self.rgba_slots.clear();
        for ((id, (rw, rh, rs, reduced)), rgba_slot) in planned.into_iter().zip(rslots) {
            let cov_slot = self.place_indexed((rw, rh))?;
            if !cov_slot.present() {
                return Err((false, true));
            }
            let res = RgbaResident {
                slot: rgba_slot,
                tex_size: (rw, rh),
                scale: rs,
                reduced,
            };
            self.slots[id as usize] = cov_slot;
            self.sizes[id as usize] = (rw, rh);
            self.rgba_slots.insert(id, res);
        }
        Ok(())
    }

    fn sync_rgba_primary_with_cap(
        &mut self,
        scene: &Scene,
        id: u32,
        cap_scale: u8,
    ) -> Result<bool, (bool, bool)> {
        let i = id as usize;
        let cov = &scene.images[i];
        if cov.width() == 0 || cov.height() == 0 {
            let old_cov = self.slots[i];
            if old_cov.present() {
                self.shelves.free(old_cov, self.sizes[i].0);
            }
            self.slots[i] = Slot::ABSENT;
            self.sizes[i] = (0, 0);
            if let Some(old_rgba) = self.rgba_slots.remove(&id)
                && old_rgba.slot.present()
                && !self.rgba_dummy
            {
                self.rgba_shelves.free(old_rgba.slot, old_rgba.tex_size.0);
            }
            return Ok(false);
        }
        let Some((rw, rh, rs, reduced)) =
            desired_rgba_resident(scene, id, self.rgba_max_side, cap_scale).map(|r| {
                if r.3 && r.2 > self.render_scale as u8 {
                    desired_rgba_resident(scene, id, self.rgba_max_side, self.render_scale as u8)
                        .unwrap_or(r)
                } else {
                    r
                }
            })
        else {
            return Err((true, false));
        };
        if let Some(existing) = self.rgba_slots.get_mut(&id)
            && existing.tex_size == (rw, rh)
            && existing.scale == rs
            && self.slots[i].present()
            && existing.slot.present()
        {
            existing.reduced = reduced;
            return Ok(false);
        }
        let old_cov = self.slots[i];
        if old_cov.present() {
            self.shelves.free(old_cov, self.sizes[i].0);
        }
        self.slots[i] = Slot::ABSENT;
        self.sizes[i] = (0, 0);
        if let Some(old_rgba) = self.rgba_slots.remove(&id)
            && old_rgba.slot.present()
            && !self.rgba_dummy
        {
            self.rgba_shelves.free(old_rgba.slot, old_rgba.tex_size.0);
        }
        if self.rgba_dummy {
            self.promote_rgba_dummy(scene, id, (rw, rh, rs, reduced))?;
            return Ok(false);
        }
        if let Some(rgba_slot) = self.try_place_or_grow_rgba(scene, (rw, rh)) {
            let cov_slot = match self.place_indexed((rw, rh)) {
                Ok(slot) => slot,
                Err(e) => {
                    self.rgba_shelves.free(rgba_slot, rw);
                    return Err(e);
                }
            };
            if !cov_slot.present() {
                self.rgba_shelves.free(rgba_slot, rw);
                return Err((false, true));
            }
            self.slots[i] = cov_slot;
            self.sizes[i] = (rw, rh);
            self.rgba_slots.insert(
                id,
                RgbaResident {
                    slot: rgba_slot,
                    tex_size: (rw, rh),
                    scale: rs,
                    reduced,
                },
            );
            return Ok(false);
        }
        if self.repack_rgba_in_place(scene, id)? {
            return Ok(true);
        }
        self.repack_rgba_fresh(scene, id)?;
        Ok(true)
    }

    fn simulate_sync(
        &mut self,
        scene: &Scene,
        rewrites_seen: u64,
        prev_scale: u32,
        signed_len: usize,
    ) -> Result<(), (bool, bool)> {
        let scale_changed = self.render_scale != prev_scale;
        let mut repacked_this_sync = false;
        if scene.rewrites != rewrites_seen {
            let rewritten = scene.rewritten_since(rewrites_seen);
            for &id in &rewritten {
                let i = id as usize;
                if i >= self.slots.len() || is_colour_companion(scene, i) || !scene.is_rgba(id) {
                    continue;
                }
                let Some(&res) = self.rgba_slots.get(&id) else {
                    continue;
                };
                let cov = &scene.images[i];
                let released = cov.width() == 0 || cov.height() == 0;
                let changed = !rgba_resident_valid(scene, id, res)
                    || res.tex_size != self.sizes[i]
                    || (!res.reduced && res.scale != scene.image_scale(id));
                if released || changed {
                    self.rgba_slots.remove(&id);
                    if res.slot.present() && !self.rgba_dummy {
                        self.rgba_shelves.free(res.slot, res.tex_size.0);
                    }
                    let old_cov = self.slots[i];
                    if old_cov.present() {
                        self.shelves.free(old_cov, self.sizes[i].0);
                    }
                    self.slots[i] = Slot::ABSENT;
                    self.sizes[i] = (0, 0);
                }
            }
            for id in rewritten {
                let i = id as usize;
                if i >= self.slots.len() || is_colour_companion(scene, i) {
                    continue;
                }
                if scene.is_rgba(id) {
                    if self.sync_rgba_primary_with_cap(scene, id, 4)? {
                        repacked_this_sync = true;
                    }
                    continue;
                }
                let (Some(&slot), Some(img)) = (self.slots.get(i), scene.images.get(i)) else {
                    continue;
                };
                let size = (img.width(), img.height());
                if size == self.sizes[i] {
                    continue;
                }
                if slot.present() {
                    self.shelves.free(slot, self.sizes[i].0);
                }
                self.slots[i] = Slot::ABSENT;
                self.sizes[i] = size;
                let new_slot = self.place_indexed(size)?;
                self.slots[i] = new_slot;
            }
        }
        let old_len = self.slots.len();
        if old_len < scene.images.len() {
            for _ in old_len..scene.images.len() {
                self.slots.push(Slot::ABSENT);
                self.sizes.push((0, 0));
            }
            for i in old_len..scene.images.len() {
                if is_colour_companion(scene, i) {
                    continue;
                }
                if scene.is_rgba(i as u32) {
                    if self.sync_rgba_primary_with_cap(scene, i as u32, 4)? {
                        repacked_this_sync = true;
                    }
                    continue;
                }
                let img = &scene.images[i];
                let size = (img.width(), img.height());
                self.sizes[i] = size;
                let slot = self.place_indexed(size)?;
                self.slots[i] = slot;
            }
        }
        if scale_changed && !repacked_this_sync {
            let scale = self.render_scale;
            if scale < prev_scale {
                let over_ids: Vec<u32> = self
                    .rgba_slots
                    .iter()
                    .filter_map(|(&id, r)| (r.reduced && r.scale > scale as u8).then_some(id))
                    .collect();
                for id in over_ids {
                    if self.sync_rgba_primary_with_cap(scene, id, scale as u8)? {
                        break;
                    }
                }
            } else {
                let reduced_ids: Vec<u32> = self
                    .rgba_slots
                    .iter()
                    .filter_map(|(&id, r)| r.reduced.then_some(id))
                    .collect();
                for id in reduced_ids {
                    if self.sync_rgba_primary_with_cap(scene, id, 4)? {
                        break;
                    }
                }
            }
        }
        for i in signed_len..scene.signed.len() {
            let img = &scene.signed[i];
            let _ = self.place_indexed((img.width, img.height))?;
        }
        Ok(())
    }
}

/// Whether `index` in `scene.images` is the colour companion plane (`id + 1`)
/// of a direct-colour RGBA primary `id`.
fn is_colour_companion(scene: &Scene, index: usize) -> bool {
    index > 0 && scene.is_rgba((index - 1) as u32)
}

/// Direct single-step center-sampled downsampling of a canonical RGBA pair
/// `(coverage, colour)` from `canonical_scale` to `target_scale` (`1..=canonical_scale`).
/// Produces identical sampling coordinates for both planes.
fn downsample_rgba_pair(scene: &Scene, id: u32, target_scale: u8) -> (u32, u32, Vec<u8>, Vec<u8>) {
    let cov = &scene.images[id as usize];
    let col = &scene.images[id as usize + 1];
    let cw = cov.width();
    let ch = cov.height();
    let (lw, lh) = scene.logical_size(id);
    let ts = u32::from(target_scale.max(1));
    let (rw, rh) = (lw * ts, lh * ts);
    if (rw, rh) == (cw, ch) {
        return (cw, ch, cov.pixels().to_vec(), col.pixels().to_vec());
    }
    let src_cov = cov.pixels();
    let src_col = col.pixels();
    let mut out_cov = Vec::with_capacity((rw * rh) as usize);
    let mut out_col = Vec::with_capacity((rw * rh * 4) as usize);
    for ry in 0..rh {
        let sy = center_texel(ry, rh, ch);
        let row_off = (sy * cw) as usize;
        for rx in 0..rw {
            let sx = center_texel(rx, rw, cw);
            let idx = row_off + sx as usize;
            out_cov.push(src_cov[idx]);
            let c4 = idx * 4;
            out_col.extend_from_slice(&src_col[c4..c4 + 4]);
        }
    }
    (rw, rh, out_cov, out_col)
}

/// Desired resident `(width, height, scale, reduced)` for RGBA primary `id`
/// given maximum atlas side `max_side` and an upper scale cap `cap_scale`
/// (which is `4` for canonical attempts, or `<= render_scale` when reducing).
fn desired_rgba_resident(
    scene: &Scene,
    id: u32,
    max_side: u32,
    cap_scale: u8,
) -> Option<(u32, u32, u8, bool)> {
    let cov = scene.images.get(id as usize)?;
    let (cw, ch) = (cov.width(), cov.height());
    if cw == 0 || ch == 0 {
        return None;
    }
    let cs = scene.image_scale(id);
    if cw <= max_side && ch <= max_side && cs <= cap_scale {
        return Some((cw, ch, cs, false));
    }
    let (lw, lh) = scene.logical_size(id);
    if lw == 0 || lh == 0 {
        return None;
    }
    let max_rs = cs.min(cap_scale.max(1));
    for rs in (1..=max_rs).rev() {
        let (rw, rh) = (lw * u32::from(rs), lh * u32::from(rs));
        if rw <= max_side && rh <= max_side {
            return Some((rw, rh, rs, rs < cs));
        }
    }
    None
}

/// Resident placement and density of an RGBA primary image's colour plane in
/// `rgba_atlas`. Its coverage plane lives in `self.slots[id]` at `tex_size`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct RgbaResident {
    slot: Slot,
    tex_size: (u32, u32),
    scale: u8,
    reduced: bool,
}

/// Candidate square sides for an RGBA atlas, starting at `preferred`
/// (`max(min_pow2, min(1024, max_side))`), falling back to `min_pow2` if smaller
/// (for tight budgets), then stepping through every intermediate power of two up
/// to `max_side` (e.g. `2048` between `1024` and `4096`).
fn candidate_rgba_sides(max_dim: u32, max_side: u32) -> Vec<u32> {
    let mut out = Vec::new();
    let min_pow2 = max_dim.max(1).next_power_of_two().min(max_side);
    let preferred = min_pow2.max(1024u32.min(max_side));
    out.push(preferred);
    if min_pow2 < preferred {
        out.push(min_pow2);
    }
    let mut s = preferred;
    while s < max_side {
        s = s.saturating_mul(2).min(max_side);
        if !out.contains(&s) {
            out.push(s);
        }
    }
    out
}

/// Validates that a resident RGBA entry's dimensions and scale are consistent
/// with `scene.images[id]` and `scene.images[id + 1]`, so atlas growth and
/// re-upload paths never panic or read with a mismatched stride.
fn rgba_resident_valid(scene: &Scene, id: u32, res: RgbaResident) -> bool {
    let (Some(cov), Some(col)) = (
        scene.images.get(id as usize),
        scene.images.get(id as usize + 1),
    ) else {
        return false;
    };
    let (cw, ch) = (cov.width(), cov.height());
    let (rw, rh) = res.tex_size;
    if cw == 0
        || ch == 0
        || rw == 0
        || rh == 0
        || col.pixels().len() != (cw as usize) * (ch as usize) * 4
    {
        return false;
    }
    if res.reduced {
        let (lw, lh) = scene.logical_size(id);
        let s = u32::from(res.scale);
        res.scale >= 1
            && res.scale <= scene.image_scale(id)
            && lw.checked_mul(s) == Some(rw)
            && lh.checked_mul(s) == Some(rh)
    } else {
        (cw, ch) == (rw, rh)
    }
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
            // Paint::Additive never writes depth (Ignore -> BlendIgnore, all others -> BlendReader).
            (Paint::Additive(..), DepthTest::Ignore) => Role::BlendIgnore,
            (Paint::Additive(..), _) => Role::BlendReader,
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
    /// The side of an indexed atlas layer.
    pub side: u32,
    /// Indexed atlas layers.
    pub layers: u32,
    /// Indexed atlas pixels given to images so far: whole shelves, from the top
    /// of each layer down to the lowest shelf opened.
    pub committed_px: u64,
    /// Palette rows uploaded.
    pub rows: usize,
    /// The side of an RGBA atlas layer (`0` while dummy).
    pub rgba_side: u32,
    /// RGBA atlas layers (`0` while dummy).
    pub rgba_layers: u32,
    /// RGBA atlas pixels committed to shelves.
    pub rgba_committed_px: u64,
    /// Total allocated GPU bytes across indexed + RGBA atlases.
    pub allocated_bytes: u64,
    /// Peak GPU bytes observed across atlas allocations (including growth overlap).
    pub peak_bytes: u64,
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
    /// The resident texel size of each image of [`Scene::images`] as it was
    /// placed: a rewrite at another size moves it (design: render (#105)).
    /// Colour companion indices (`id + 1`) stay `(0, 0)` with `Slot::ABSENT`.
    sizes: Vec<(u32, u32)>,
    /// The logical 1× size of each image of [`Scene::images`] when placed, so
    /// a same-texel-size logical resize still invalidates [`CellCull`].
    logical_sizes: Vec<(u32, u32)>,
    /// Atlas slots of [`Scene::signed`].
    signed_slots: Vec<Slot>,
    /// Resident colour-plane slots and scales of RGBA primaries (`Scene::colours`),
    /// keyed strictly by primary image ID.
    rgba_slots: BTreeMap<u32, RgbaResident>,
    rows_per_column: u32,
    atlas: wgpu::Texture,
    atlas_layers: u32,
    /// Dedicated `Rgba8Uint` 2D array texture for direct-colour planes
    /// (`1×1×2` dummy while `rgba_dummy == true`).
    rgba_atlas: wgpu::Texture,
    rgba_dummy: bool,
    rgba_side: u32,
    rgba_max_side: u32,
    rgba_layers: u32,
    rgba_shelves: Shelves,
    rgba_budget: u64,
    indexed_budget: u64,
    /// Shared in-flight retired RGBA + indexed atlas byte counters decremented
    /// on `queue.on_submitted_work_done`.
    retired_bytes: Arc<RetiredAtlasBytes>,
    peak_atlas_bytes: u64,
    /// Current target render density (`1..=4`) used when reducing oversized or
    /// over-budget HD residents.
    render_scale: u32,
    /// Whether the adapter uses the GL/WebGL2 backend (needs >= 2 layers and
    /// `layers % 6 != 0` on square array textures).
    gl_backend: bool,
    /// Whether atlas growth can copy layers on the GPU (`Vulkan`, `Metal`,
    /// `Dx12`, `BrowserWebGpu`); GL/WebGL2 backends re-upload from the scene
    /// instead.
    gpu_atlas_copy: bool,
    /// The device's normalized limit on array atlas layers.
    max_layers: u32,
    shelves: Shelves,
    row_count: usize,
    /// The scene's [`Scene::rewrites`] when last uploaded or synced.
    rewrites_seen: u64,
    /// The scene's [`Scene::row_rewrites`] when last uploaded or synced
    /// (design: render (#107)).
    row_rewrites_seen: u64,
    /// Whether `rows` currently holds full 24-bit RGB (`true`) or canonical
    /// expanded 5-6-5 (`false`).
    rows_true_color: bool,
    rows: wgpu::Texture,
    /// The light-alpha texture and its logical 1× view size.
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
    /// with (S-0102 claim 32), sized independently to the physical target size.
    backdrop: (wgpu::Texture, (u32, u32)),
    /// The counters since the last [`MapRenderer::take_stats`].
    stats: MapStats,
    /// The last frame's cell-pass prefix (or full frame when `prefix_hit` is
    /// false) as held in the instance buffer, and view rectangles.
    list: Vec<Instance>,
    /// The last frame's object-pass instances after `cell_prefix.instances`,
    /// swapped in O(1) on `prefix_hit` frames to avoid copying the object pass
    /// into `list`.
    obj_list: Vec<Instance>,
    rects: Vec<[u32; 4]>,
    /// The list before the last, kept for its room.
    spare: Vec<Instance>,
    /// Reusable scratch buffer for packing object-pass instances in pass order.
    ordered: Vec<Instance>,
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
    /// Reusable staging buffer (`(buffer, byte_capacity)`) and pending queue
    /// for batching indexed-atlas uploads into a single `write_buffer` +
    /// `CommandEncoder` per [`Self::sync_for_scale`] (eliminates per-image
    /// staging buffer allocation/deallocation churn).
    staging_buf: Option<(wgpu::Buffer, u64)>,
    staging_bytes: Vec<u8>,
    pending_uploads: Vec<(Slot, u32, u32, u64, u32)>,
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
    render_scale: u32,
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

    /// Like [`Self::new`], sharing in-flight retired atlas byte counters
    /// across rebuilds and targeting `render_scale` (`1..=4`).
    pub fn new_scaled(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
        retired_bytes: Arc<RetiredAtlasBytes>,
        render_scale: u32,
    ) -> Result<Self, UploadError> {
        Self::with_side_and_budgets(
            device,
            queue,
            scene,
            target_format,
            ATLAS_SIDE,
            rgba_atlas_budget(device),
            indexed_atlas_budget(device),
            retired_bytes,
            render_scale,
        )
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
        Self::with_side_and_budgets(
            device,
            queue,
            scene,
            target_format,
            side,
            rgba_atlas_budget(device),
            indexed_atlas_budget(device),
            Arc::new(RetiredAtlasBytes::new()),
            1,
        )
    }

    /// Constructor allowing the caller to share in-flight retired atlas byte
    /// counters across rebuilds, configure the RGBA atlas byte budget, and set
    /// the initial target render density (`1..=4`). Uses the device's default
    /// indexed atlas byte budget.
    #[allow(clippy::too_many_arguments)]
    pub fn with_side_and_budget(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
        side: u32,
        rgba_budget: u64,
        retired_bytes: Arc<RetiredAtlasBytes>,
        render_scale: u32,
    ) -> Result<Self, UploadError> {
        Self::with_side_and_budgets(
            device,
            queue,
            scene,
            target_format,
            side,
            rgba_budget,
            indexed_atlas_budget(device),
            retired_bytes,
            render_scale,
        )
    }

    /// Full constructor allowing the caller to share in-flight retired atlas
    /// byte counters across rebuilds, configure both RGBA and indexed atlas
    /// byte budgets, and set the initial target render density (`1..=4`).
    #[allow(clippy::too_many_arguments)]
    pub fn with_side_and_budgets(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        target_format: wgpu::TextureFormat,
        side: u32,
        rgba_budget: u64,
        indexed_budget: u64,
        retired_bytes: Arc<RetiredAtlasBytes>,
        render_scale: u32,
    ) -> Result<Self, UploadError> {
        // design: render (#531): the pass draws in COLOR_FORMAT, into a target of it or its sRGB form
        if target_format.remove_srgb_suffix() != COLOR_FORMAT {
            return Err(UploadError(format!(
                "a map target of {target_format:?}, not {COLOR_FORMAT:?} or its sRGB form"
            )));
        }
        let limits = device.limits();
        let side = limits.max_texture_dimension_2d.min(side).max(1);
        let gl_backend = matches!(device.adapter_info().backend, wgpu::Backend::Gl);
        let max_layers = safe_max_layers(limits.max_texture_array_layers, gl_backend);
        let gpu_atlas_copy = matches!(
            device.adapter_info().backend,
            wgpu::Backend::Vulkan
                | wgpu::Backend::Metal
                | wgpu::Backend::Dx12
                | wgpu::Backend::BrowserWebGpu
        );
        let render_scale = render_scale.clamp(1, 4);

        let in_flight_rgba = retired_bytes.rgba_bytes();
        let in_flight_indexed = retired_bytes.indexed_bytes();
        let in_flight_total = in_flight_rgba.saturating_add(in_flight_indexed);

        let plan = plan_cold_scene(
            scene,
            side,
            max_layers,
            gl_backend,
            render_scale,
            rgba_budget,
            indexed_budget,
            in_flight_rgba,
            in_flight_indexed,
        )
        .map_err(|(rgba_ov, idx_ov)| {
            if rgba_ov && idx_ov {
                UploadError(
                    "RGBA and indexed images exceed the GPU atlas layer or byte budget".into(),
                )
            } else if rgba_ov {
                UploadError("RGBA images exceed the GPU atlas layer or byte budget".into())
            } else {
                UploadError("indexed images exceed the GPU atlas layer or byte budget".into())
            }
        })?;

        let ColdPlan {
            rgba_dummy,
            rgba_side,
            rgba_layers,
            rgba_shelves,
            rgba_slots,
            slots,
            signed_slots,
            sizes,
            logical_sizes,
            shelves,
            layers,
        } = plan;

        let rgba_atlas = if rgba_dummy {
            rgba_atlas_texture(device, 1, 2, gpu_atlas_copy)
        } else {
            rgba_atlas_texture(device, rgba_side, rgba_layers, gpu_atlas_copy)
        };
        warn_absent(
            sizes.iter().copied().zip(slots.iter().copied()).chain(
                scene
                    .signed
                    .iter()
                    .map(|i| (i.width, i.height))
                    .zip(signed_slots.iter().copied()),
            ),
            side,
        );
        let atlas_texture = atlas_texture(device, side, layers, gpu_atlas_copy);
        // Upload indexed images, RGBA coverage + colour planes, and signed depth images.
        for (i, &slot) in slots.iter().enumerate() {
            if is_colour_companion(scene, i) {
                continue;
            }
            if let Some(res) = rgba_slots.get(&(i as u32)) {
                if res.reduced {
                    let (rw, rh, cov, col) = downsample_rgba_pair(scene, i as u32, res.scale);
                    write_image(queue, &atlas_texture, slot, rw, rh, &cov);
                    write_rgba_image(queue, &rgba_atlas, res.slot, rw, rh, &col);
                } else {
                    let cov = &scene.images[i];
                    let col = &scene.images[i + 1];
                    write_image(
                        queue,
                        &atlas_texture,
                        slot,
                        cov.width(),
                        cov.height(),
                        cov.pixels(),
                    );
                    write_rgba_image(
                        queue,
                        &rgba_atlas,
                        res.slot,
                        cov.width(),
                        cov.height(),
                        col.pixels(),
                    );
                }
            } else {
                let img = &scene.images[i];
                write_image(
                    queue,
                    &atlas_texture,
                    slot,
                    img.width(),
                    img.height(),
                    img.pixels(),
                );
            }
        }
        for (img, &slot) in scene.signed.iter().zip(&signed_slots) {
            write_image(
                queue,
                &atlas_texture,
                slot,
                img.width,
                img.height,
                bytemuck::cast_slice::<i8, u8>(&img.values),
            );
        }
        let (rows_texture, rows_per_column) =
            rows_texture(device, queue, scene, row_side(device), false)?;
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
                wgpu::BindGroupLayoutEntry {
                    binding: 5,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Uint,
                        view_dimension: wgpu::TextureViewDimension::D2Array,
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
            &rgba_atlas,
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
        let initial_bytes = indexed_atlas_bytes_for(side, layers)
            .saturating_add(if rgba_dummy {
                0
            } else {
                rgba_atlas_bytes(rgba_side, rgba_layers)
            })
            .saturating_add(in_flight_total.max(retired_bytes.total_bytes()));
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
            logical_sizes,
            signed_slots,
            rgba_slots,
            rows_per_column,
            atlas: atlas_texture,
            atlas_layers: layers,
            rgba_atlas,
            rgba_dummy,
            rgba_side,
            rgba_max_side: side,
            rgba_layers,
            rgba_shelves,
            rgba_budget,
            indexed_budget,
            retired_bytes,
            peak_atlas_bytes: initial_bytes,
            render_scale,
            gl_backend,
            gpu_atlas_copy,
            max_layers,
            shelves,
            row_count: scene.rows.len(),
            rewrites_seen: scene.rewrites,
            row_rewrites_seen: scene.row_rewrites,
            rows_true_color: false,
            rows: rows_texture,
            alpha: (alpha, (1, 1)),
            alpha_default: true,
            alpha_held: Vec::new(),
            alpha_tag: None,
            alpha_scratch: Vec::new(),
            backdrop: (backdrop, (1, 1)),
            stats: MapStats::default(),
            list: Vec::new(),
            obj_list: Vec::new(),
            rects: Vec::new(),
            spare: Vec::new(),
            ordered: Vec::new(),
            list_held: false,
            atlas_slot_rev: 0,
            next_cull_id: 0,
            cull: None,
            cell_prefix: None,
            cell_prefix_hits: 0,
            resized: Vec::new(),
            near: Vec::new(),
            staging_buf: None,
            staging_bytes: Vec::new(),
            pending_uploads: Vec::new(),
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
        let indexed_bytes = self.indexed_atlas_bytes();
        let rgba_bytes = self.active_rgba_bytes();
        let allocated_bytes = indexed_bytes + rgba_bytes;
        let peak_now = allocated_bytes.saturating_add(self.retired_bytes.total_bytes());
        AtlasUse {
            side: self.shelves.side,
            layers: self.atlas_layers,
            committed_px: self.shelves.committed(),
            rows: self.row_count,
            rgba_side: if self.rgba_dummy { 0 } else { self.rgba_side },
            rgba_layers: if self.rgba_dummy { 0 } else { self.rgba_layers },
            rgba_committed_px: if self.rgba_dummy {
                0
            } else {
                self.rgba_shelves.committed()
            },
            allocated_bytes,
            peak_bytes: self.peak_atlas_bytes.max(peak_now),
        }
    }

    /// Accounts for this renderer's active `Rgba8Uint` and `R8Uint` atlas bytes
    /// as retired-in-flight until `queue` finishes submitted work (used before
    /// dropping an old renderer during an immediate rebuild). Safe to call
    /// repeatedly: a second call charges zero additional bytes.
    pub fn retire_to_queue(&mut self, queue: &wgpu::Queue) {
        let rgba_bytes = self.active_rgba_bytes();
        let indexed_bytes = self.indexed_atlas_bytes();
        if rgba_bytes > 0 {
            self.rgba_dummy = true;
            self.rgba_side = 1;
            self.rgba_layers = 2;
            self.rgba_slots.clear();
            self.rgba_shelves = Shelves::new(1, 2);
        }
        if indexed_bytes > 0 {
            self.atlas_layers = 0;
            self.shelves = Shelves::new(self.shelves.side, 0);
        }
        if rgba_bytes > 0 || indexed_bytes > 0 {
            self.retire_atlas_bytes(queue, rgba_bytes, indexed_bytes);
        }
    }

    fn active_rgba_bytes(&self) -> u64 {
        if self.rgba_dummy {
            0
        } else {
            rgba_atlas_bytes(self.rgba_side, self.rgba_layers)
        }
    }

    /// The most bytes the direct-colour atlas may take on this device.
    pub fn rgba_budget(&self) -> u64 {
        self.rgba_budget
    }

    /// Sampling grid for coverage of a synchronized RGBA image. A reduced
    /// resident is center-sampled from the source, then magnified for drawing.
    /// A native resident can instead be sampled directly at the render scale.
    pub fn rgba_coverage_scale(&self, id: u32) -> Option<u8> {
        self.rgba_slots
            .get(&id)
            .map(|r| r.scale.min(self.render_scale as u8))
    }

    /// The most bytes the indexed atlas may take on this device.
    pub fn indexed_budget(&self) -> u64 {
        self.indexed_budget
    }

    fn indexed_atlas_bytes(&self) -> u64 {
        indexed_atlas_bytes_for(self.shelves.side, self.atlas_layers)
    }

    fn note_peak(&mut self, extra_bytes: u64) {
        let total = self
            .indexed_atlas_bytes()
            .saturating_add(self.active_rgba_bytes())
            .saturating_add(self.retired_bytes.total_bytes())
            .saturating_add(extra_bytes);
        self.peak_atlas_bytes = self.peak_atlas_bytes.max(total);
    }

    fn can_allocate_rgba(&self, new_bytes: u64) -> bool {
        let in_flight = self.retired_bytes.rgba_bytes();
        self.active_rgba_bytes()
            .saturating_add(in_flight)
            .saturating_add(new_bytes)
            <= self.rgba_budget
    }

    fn retire_atlas_bytes(&self, queue: &wgpu::Queue, rgba_bytes: u64, indexed_bytes: u64) {
        if rgba_bytes == 0 && indexed_bytes == 0 {
            return;
        }
        queue.on_submitted_work_done(self.retired_bytes.begin_retire(rgba_bytes, indexed_bytes));
    }

    fn retire_rgba_bytes(&self, queue: &wgpu::Queue, bytes: u64) {
        self.retire_atlas_bytes(queue, bytes, 0);
    }

    fn retire_indexed_bytes(&self, queue: &wgpu::Queue, bytes: u64) {
        self.retire_atlas_bytes(queue, 0, bytes);
    }

    /// Cold preflight checking whether a brand-new [`MapRenderer`] can be built
    /// for `scene` on `device` at `render_scale` given in-flight `retired` bytes.
    pub fn preflight_new(
        device: &wgpu::Device,
        scene: &Scene,
        retired: &RetiredAtlasBytes,
        render_scale: u32,
    ) -> Result<(), AtlasCapacityError> {
        Self::preflight_new_with_budgets(
            device,
            scene,
            retired,
            render_scale,
            ATLAS_SIDE,
            rgba_atlas_budget(device),
            indexed_atlas_budget(device),
        )
    }

    /// Cold preflight with explicit `side`, `rgba_budget`, and `indexed_budget`
    /// (for tests and custom budget configurations).
    #[allow(clippy::too_many_arguments)]
    pub fn preflight_new_with_budgets(
        device: &wgpu::Device,
        scene: &Scene,
        retired: &RetiredAtlasBytes,
        render_scale: u32,
        side: u32,
        rgba_budget: u64,
        indexed_budget: u64,
    ) -> Result<(), AtlasCapacityError> {
        if row_layout(scene.rows.len(), row_side(device)).is_none() {
            return Err(AtlasCapacityError {
                transient_in_flight: false,
                needs_live_retire: false,
                rgba_overflow: false,
                indexed_overflow: true,
            });
        }
        let limits = device.limits();
        let side = limits.max_texture_dimension_2d.min(side).max(1);
        let gl_backend = matches!(device.adapter_info().backend, wgpu::Backend::Gl);
        let max_layers = safe_max_layers(limits.max_texture_array_layers, gl_backend);
        let in_rgba = retired.rgba_bytes();
        let in_idx = retired.indexed_bytes();
        match plan_cold_scene(
            scene,
            side,
            max_layers,
            gl_backend,
            render_scale,
            rgba_budget,
            indexed_budget,
            in_rgba,
            in_idx,
        ) {
            Ok(_) => Ok(()),
            Err((rgba_overflow, indexed_overflow)) => {
                let fits_cold = (in_rgba > 0 || in_idx > 0)
                    && plan_cold_scene(
                        scene,
                        side,
                        max_layers,
                        gl_backend,
                        render_scale,
                        rgba_budget,
                        indexed_budget,
                        0,
                        0,
                    )
                    .is_ok();
                Err(AtlasCapacityError {
                    transient_in_flight: fits_cold,
                    needs_live_retire: false,
                    rgba_overflow,
                    indexed_overflow,
                })
            }
        }
    }

    /// Incremental preflight checking whether [`Self::sync_for_scale_opts`]
    /// will succeed for `scene` on this existing renderer without allocating
    /// GPU resources or mutating `self`.
    pub fn preflight_scene(
        &self,
        device: &wgpu::Device,
        scene: &Scene,
        retired: &RetiredAtlasBytes,
        render_scale: u32,
        _opts: RenderOptions,
    ) -> Result<(), AtlasCapacityError> {
        if row_layout(scene.rows.len(), row_side(device)).is_none() {
            return Err(AtlasCapacityError {
                transient_in_flight: false,
                needs_live_retire: false,
                rgba_overflow: false,
                indexed_overflow: true,
            });
        }
        let scale = render_scale.clamp(1, 4);
        // Fast path: nothing in the scene's images, rewrites, or render_scale changed.
        if scene.images.len() == self.slots.len()
            && scene.signed.len() == self.signed_slots.len()
            && scene.rewrites == self.rewrites_seen
            && scale == self.render_scale
            && self.atlas_layers > 0
        {
            return Ok(());
        }
        let has_live = self.active_rgba_bytes() > 0 || self.indexed_atlas_bytes() > 0;
        let has_retired = retired.rgba_bytes() > 0 || retired.indexed_bytes() > 0;
        // Scene shrank or renderer was already retired: evaluate cold rebuild.
        if scene.images.len() < self.slots.len()
            || scene.signed.len() < self.signed_slots.len()
            || self.atlas_layers == 0
        {
            return match plan_cold_scene(
                scene,
                self.shelves.side,
                self.max_layers,
                self.gl_backend,
                scale,
                self.rgba_budget,
                self.indexed_budget,
                0,
                0,
            ) {
                Ok(_) => Err(AtlasCapacityError {
                    transient_in_flight: has_live || has_retired,
                    needs_live_retire: has_live,
                    rgba_overflow: false,
                    indexed_overflow: true,
                }),
                Err((rgba_overflow, indexed_overflow)) => Err(AtlasCapacityError {
                    transient_in_flight: false,
                    needs_live_retire: false,
                    rgba_overflow,
                    indexed_overflow,
                }),
            };
        }

        let mut sim = SimAtlases {
            shelves: self.shelves.clone(),
            slots: self.slots.clone(),
            sizes: self.sizes.clone(),
            atlas_layers: self.atlas_layers,
            rgba_dummy: self.rgba_dummy,
            rgba_side: self.rgba_side,
            rgba_max_side: self.rgba_max_side,
            rgba_layers: self.rgba_layers,
            rgba_shelves: self.rgba_shelves.clone(),
            rgba_slots: self.rgba_slots.clone(),
            render_scale: scale,
            max_layers: self.max_layers,
            gl_backend: self.gl_backend,
            rgba_budget: self.rgba_budget,
            indexed_budget: self.indexed_budget,
            retired_rgba: retired.rgba_bytes(),
            retired_indexed: retired.indexed_bytes(),
        };
        let sim_res = sim.simulate_sync(
            scene,
            self.rewrites_seen,
            self.render_scale,
            self.signed_slots.len(),
        );
        match sim_res {
            Ok(()) => Ok(()),
            Err((sim_rgba_ov, sim_idx_ov)) => {
                let cold_zero = plan_cold_scene(
                    scene,
                    self.shelves.side,
                    self.max_layers,
                    self.gl_backend,
                    scale,
                    self.rgba_budget,
                    self.indexed_budget,
                    0,
                    0,
                );
                let (fits_cold, rgba_overflow, indexed_overflow) = match cold_zero {
                    Ok(_) => (true, sim_rgba_ov, sim_idx_ov),
                    Err((cr, ci)) => (false, sim_rgba_ov || cr, sim_idx_ov || ci),
                };
                Err(AtlasCapacityError {
                    transient_in_flight: fits_cold && (has_live || has_retired),
                    needs_live_retire: fits_cold && has_live,
                    rgba_overflow,
                    indexed_overflow,
                })
            }
        }
    }

    fn rebuild_bind_group(&mut self, device: &wgpu::Device) {
        self.bind_group = bind_group(
            device,
            &self.layout,
            &self.view_buffer,
            &self.atlas,
            &self.rows,
            &self.alpha.0,
            &self.backdrop.0,
            &self.rgba_atlas,
        );
    }

    /// Uploads what `scene` gained since the upload or the last sync.
    pub fn sync(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
    ) -> Result<(), UploadError> {
        self.sync_for_scale(device, queue, scene, self.render_scale)
    }

    /// [`Self::sync`] at target render density `render_scale` (`1..=4`),
    /// re-evaluating any reduced RGBA residents if `render_scale` changed.
    pub fn sync_for_scale(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        render_scale: u32,
    ) -> Result<(), UploadError> {
        self.sync_for_scale_opts(device, queue, scene, render_scale, RenderOptions::default())
    }

    /// [`Self::sync_for_scale`] with presentation [`RenderOptions`] (re-uploads
    /// palette rows when `opts.true_color` changes).
    pub fn sync_for_scale_opts(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        render_scale: u32,
        opts: RenderOptions,
    ) -> Result<(), UploadError> {
        let synced = self.sync_images(device, queue, scene, render_scale, opts);
        // design: render (#130): the uploads go to the queue here, never onto a frame's encoder: a frame that gets no surface texture drops its encoder, and the images were already counted as uploaded
        self.flush_atlas_uploads(device, queue);
        synced
    }

    /// [`Self::sync_for_scale_opts`], with indexed-atlas images left in
    /// [`Self::pending_uploads`].
    fn sync_images(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        render_scale: u32,
        opts: RenderOptions,
    ) -> Result<(), UploadError> {
        if scene.images.len() < self.slots.len() || scene.signed.len() < self.signed_slots.len() {
            return Err(UploadError("the scene lost images".into()));
        }
        let prev_scale = self.render_scale;
        let scale = render_scale.clamp(1, 4);
        let scale_changed = scale != prev_scale;
        self.render_scale = scale;
        let mut repacked_this_sync = false;
        let row_mode_changed = opts.true_color != self.rows_true_color;
        self.rows_true_color = opts.true_color;

        if scene.rewrites != self.rewrites_seen {
            let rewritten = scene.rewritten_since(self.rewrites_seen);
            // Pre-pass: evict any rewritten RGBA primary whose current scene
            // image was released (0 × 0) or whose canonical dimensions/scale no
            // longer match its resident entry, before placing any rewritten
            // image that could trigger atlas growth or repacking.
            for &id in &rewritten {
                let i = id as usize;
                if i >= self.slots.len() || is_colour_companion(scene, i) || !scene.is_rgba(id) {
                    continue;
                }
                let Some(&res) = self.rgba_slots.get(&id) else {
                    continue;
                };
                let cov = &scene.images[i];
                let released = cov.width() == 0 || cov.height() == 0;
                let changed = !rgba_resident_valid(scene, id, res)
                    || res.tex_size != self.sizes[i]
                    || (!res.reduced && res.scale != scene.image_scale(id));
                if released || changed {
                    self.rgba_slots.remove(&id);
                    if res.slot.present() && !self.rgba_dummy {
                        self.rgba_shelves.free(res.slot, res.tex_size.0);
                    }
                    let old_cov = self.slots[i];
                    if old_cov.present() {
                        self.shelves.free(old_cov, self.sizes[i].0);
                    }
                    self.slots[i] = Slot::ABSENT;
                    self.sizes[i] = (0, 0);
                    self.resized.push(id);
                    self.note_primary_slot_change(scene, id);
                }
            }
            // design: perf (#549): only those rewritten since, in index order as before
            for id in rewritten {
                let i = id as usize;
                if i >= self.slots.len() || is_colour_companion(scene, i) {
                    continue;
                }
                if scene.is_rgba(id) {
                    self.flush_atlas_uploads(device, queue);
                    if self.sync_rgba_primary(device, queue, scene, id)? {
                        repacked_this_sync = true;
                    }
                    continue;
                }
                let (Some(&slot), Some(img)) = (self.slots.get(i), scene.images.get(i)) else {
                    continue;
                };
                let size = (img.width(), img.height());
                let logical = scene.logical_size(id);
                let logical_changed = logical != self.logical_sizes[i];
                self.logical_sizes[i] = logical;
                if size == self.sizes[i] {
                    if logical_changed {
                        self.resized.push(id);
                        if let Some(c) = &mut self.cull {
                            c.refresh_refs(scene);
                        }
                        if self.cull.as_ref().is_none_or(|c| c.uses_image(id)) {
                            self.atlas_slot_rev = self.atlas_slot_rev.wrapping_add(1);
                        }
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
        let old_len = self.slots.len();
        if old_len < scene.images.len() {
            for i in old_len..scene.images.len() {
                self.slots.push(Slot::ABSENT);
                self.sizes.push((0, 0));
                self.logical_sizes.push(if is_colour_companion(scene, i) {
                    (0, 0)
                } else {
                    scene.logical_size(i as u32)
                });
            }
            for i in old_len..scene.images.len() {
                if is_colour_companion(scene, i) {
                    continue;
                }
                if scene.is_rgba(i as u32) {
                    self.flush_atlas_uploads(device, queue);
                    if self.sync_rgba_primary(device, queue, scene, i as u32)? {
                        repacked_this_sync = true;
                    }
                    continue;
                }
                let img = &scene.images[i];
                let size = (img.width(), img.height());
                self.sizes[i] = size;
                if self.cull.as_ref().is_some_and(|c| c.uses_image(i as u32)) {
                    self.atlas_slot_rev = self.atlas_slot_rev.wrapping_add(1);
                }
                let slot = self.place(device, queue, scene, size)?;
                self.slots[i] = slot;
                self.write(queue, slot, size.0, size.1, img.pixels());
            }
        }
        if scale_changed && !repacked_this_sync {
            if scale < prev_scale {
                // Scale decreased: only step down reduced residents whose
                // resident density now exceeds `scale` (directly from canonical
                // to `<= scale`), never speculatively upgrading budget-reduced
                // residents to canonical 4×.
                let over_ids: Vec<u32> = self
                    .rgba_slots
                    .iter()
                    .filter_map(|(&id, r)| (r.reduced && r.scale > scale as u8).then_some(id))
                    .collect();
                for id in over_ids {
                    if self.sync_rgba_primary_with_cap(device, queue, scene, id, scale as u8)? {
                        break;
                    }
                }
            } else {
                // Scale increased: attempt to upgrade reduced RGBA residents;
                // stop immediately if any triggers a full repack (which already
                // re-evaluates every resident at `<= scale`).
                let reduced_ids: Vec<u32> = self
                    .rgba_slots
                    .iter()
                    .filter_map(|(&id, r)| r.reduced.then_some(id))
                    .collect();
                for id in reduced_ids {
                    if self.sync_rgba_primary(device, queue, scene, id)? {
                        break;
                    }
                }
            }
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
        if row_mode_changed && scene.rows.len() <= room {
            if !scene.rows.is_empty() {
                self.write_row_range(queue, scene, 0, scene.rows.len());
            }
            self.row_count = scene.rows.len();
            self.row_rewrites_seen = scene.row_rewrites;
        } else if scene.rows.len() > self.row_count && scene.rows.len() <= room {
            // design: render (#107): rows appended within the texture's room are written on
            // their own
            self.write_row_range(queue, scene, self.row_count, scene.rows.len());
            self.row_count = scene.rows.len();
        } else if scene.rows.len() != self.row_count || row_mode_changed {
            let (rows, per_column) =
                rows_texture(device, queue, scene, row_side(device), self.rows_true_color)?;
            self.stats.uploads += 1;
            self.stats.upload_bytes += u64::from(rows.width()) * u64::from(rows.height()) * 4;
            self.rows = rows;
            self.rows_per_column = per_column;
            self.row_count = scene.rows.len();
            self.rebuild_bind_group(device);
        }
        Ok(())
    }

    /// Synchronizes an RGBA primary `id` (both coverage in `atlas` and colour
    /// in `rgba_atlas`). Returns `Ok(true)` if a full repack ran.
    fn sync_rgba_primary(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        id: u32,
    ) -> Result<bool, UploadError> {
        self.sync_rgba_primary_with_cap(device, queue, scene, id, 4)
    }

    /// Synchronizes an RGBA primary `id` with upper scale cap `cap_scale`
    /// (`4` for canonical attempts, or `<= render_scale` when stepping down).
    /// Returns `Ok(true)` if a full repack ran.
    fn sync_rgba_primary_with_cap(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        id: u32,
        cap_scale: u8,
    ) -> Result<bool, UploadError> {
        let i = id as usize;
        let logical = scene.logical_size(id);
        let logical_changed = logical != self.logical_sizes[i];
        self.logical_sizes[i] = logical;

        // Release (0 × 0): free both planes and keep the pair reserved.
        let cov = &scene.images[i];
        if cov.width() == 0 || cov.height() == 0 {
            let old_cov = self.slots[i];
            if old_cov.present() {
                self.shelves.free(old_cov, self.sizes[i].0);
            }
            self.slots[i] = Slot::ABSENT;
            self.sizes[i] = (0, 0);
            if let Some(old_rgba) = self.rgba_slots.remove(&id)
                && old_rgba.slot.present()
                && !self.rgba_dummy
            {
                self.rgba_shelves.free(old_rgba.slot, old_rgba.tex_size.0);
            }
            self.resized.push(id);
            self.note_primary_slot_change(scene, id);
            return Ok(false);
        }

        let Some((rw, rh, rs, reduced)) =
            desired_rgba_resident(scene, id, self.rgba_max_side, cap_scale).map(|r| {
                if r.3 && r.2 > self.render_scale as u8 {
                    desired_rgba_resident(scene, id, self.rgba_max_side, self.render_scale as u8)
                        .unwrap_or(r)
                } else {
                    r
                }
            })
        else {
            return Err(UploadError(format!(
                "RGBA image {id} exceeds the device's texture dimension limit"
            )));
        };

        // Fast path: same resident size & scale as already placed.
        // Update `reduced` so canonical<->reduced transitions always use the
        // right stride/downsampling path.
        if let Some(existing) = self.rgba_slots.get_mut(&id)
            && existing.tex_size == (rw, rh)
            && existing.scale == rs
            && self.slots[i].present()
            && existing.slot.present()
        {
            existing.reduced = reduced;
            let updated = *existing;
            if logical_changed {
                self.resized.push(id);
                self.note_primary_slot_change(scene, id);
            } else if self.cull.as_ref().is_some_and(|c| c.uses_image(id)) {
                // Partial-alpha change can add or remove a backdrop copy.
                self.cell_prefix = None;
            }
            self.write_rgba_primary(queue, scene, id, self.slots[i], updated);
            return Ok(false);
        }

        // Free any previous slots for `id` before placing the new size.
        let old_cov = self.slots[i];
        if old_cov.present() {
            self.shelves.free(old_cov, self.sizes[i].0);
        }
        self.slots[i] = Slot::ABSENT;
        self.sizes[i] = (0, 0);
        if let Some(old_rgba) = self.rgba_slots.remove(&id)
            && old_rgba.slot.present()
            && !self.rgba_dummy
        {
            self.rgba_shelves.free(old_rgba.slot, old_rgba.tex_size.0);
        }
        self.resized.push(id);
        self.note_primary_slot_change(scene, id);

        // Promote dummy atlas on first real RGBA primary.
        if self.rgba_dummy {
            self.promote_rgba_dummy(device, queue, scene, id, (rw, rh, rs, reduced))?;
            return Ok(false);
        }

        // Try placing in the current `rgba_atlas`, or grow if budget permits.
        if let Some(rgba_slot) = self.try_place_or_grow_rgba(device, queue, scene, (rw, rh))? {
            let cov_slot = match self.place(device, queue, scene, (rw, rh)) {
                Ok(slot) => slot,
                Err(e) => {
                    self.rgba_shelves.free(rgba_slot, rw);
                    return Err(e);
                }
            };
            if !cov_slot.present() {
                self.rgba_shelves.free(rgba_slot, rw);
                return Err(UploadError(
                    "RGBA coverage plane could not be placed in the indexed atlas".into(),
                ));
            }
            let resident = RgbaResident {
                slot: rgba_slot,
                tex_size: (rw, rh),
                scale: rs,
                reduced,
            };
            self.slots[i] = cov_slot;
            self.sizes[i] = (rw, rh);
            self.rgba_slots.insert(id, resident);
            self.write_rgba_primary(queue, scene, id, cov_slot, resident);
            return Ok(false);
        }

        // Budget or layer limit prevented normal growth: first try in-place
        // repacking on the existing `rgba_atlas` by stepping down earlier HD
        // residents (zero new texture allocation!).
        if self.repack_rgba_in_place(device, queue, scene, id)? {
            return Ok(true);
        }

        // Final fallback: allocate a fresh 1×-repacked `rgba_atlas` if in-flight
        // accounting permits, otherwise return `UploadError` (CPU fallback).
        self.repack_rgba_fresh(device, queue, scene, id)?;
        Ok(true)
    }

    fn note_primary_slot_change(&mut self, scene: &Scene, id: u32) {
        if let Some(c) = &mut self.cull {
            c.refresh_refs(scene);
        }
        if self.cull.as_ref().is_none_or(|c| c.uses_image(id)) {
            self.atlas_slot_rev = self.atlas_slot_rev.wrapping_add(1);
            self.cell_prefix = None;
        }
    }

    fn write_rgba_primary(
        &mut self,
        queue: &wgpu::Queue,
        scene: &Scene,
        id: u32,
        cov_slot: Slot,
        res: RgbaResident,
    ) {
        let (rw, rh) = res.tex_size;
        if rw == 0 || rh == 0 {
            return;
        }
        if res.reduced {
            let (dw, dh, cov, col) = downsample_rgba_pair(scene, id, res.scale);
            self.write(queue, cov_slot, dw, dh, &cov);
            self.write_rgba(queue, res.slot, dw, dh, &col);
        } else {
            let cov = &scene.images[id as usize];
            let col = &scene.images[id as usize + 1];
            self.write(queue, cov_slot, rw, rh, cov.pixels());
            self.write_rgba(queue, res.slot, rw, rh, col.pixels());
        }
    }

    fn write_rgba(&mut self, queue: &wgpu::Queue, slot: Slot, w: u32, h: u32, pixels: &[u8]) {
        if w > 0 && h > 0 && slot.present() {
            self.stats.uploads += 1;
            self.stats.upload_bytes += u64::from(w) * u64::from(h) * 4;
            write_rgba_image(queue, &self.rgba_atlas, slot, w, h, pixels);
        }
    }

    fn promote_rgba_dummy(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        id: u32,
        initial: (u32, u32, u8, bool),
    ) -> Result<(), UploadError> {
        let (mut rw, mut rh, mut rs, mut reduced) = initial;
        let layers = safe_layers(2, self.max_layers, self.gl_backend);
        let mut chosen_side = None;
        loop {
            let max_dim = rw.max(rh);
            let min_pow2 = max_dim.next_power_of_two().min(self.rgba_max_side);
            let preferred = min_pow2.max(1024u32.min(self.rgba_max_side));
            for cside in [preferred, min_pow2] {
                if cside >= max_dim && self.can_allocate_rgba(rgba_atlas_bytes(cside, layers)) {
                    chosen_side = Some(cside);
                    break;
                }
            }
            if chosen_side.is_some() {
                break;
            }
            let next_cap = if rs > self.render_scale as u8 {
                self.render_scale as u8
            } else {
                rs.saturating_sub(1)
            };
            if next_cap == 0 {
                break;
            }
            let Some((nw, nh, nrs, nred)) =
                desired_rgba_resident(scene, id, self.rgba_max_side, next_cap)
            else {
                break;
            };
            (rw, rh, rs, reduced) = (nw, nh, nrs, nred);
        }
        let Some(side) = chosen_side else {
            return Err(UploadError(
                "RGBA atlas cannot be promoted within byte budget".into(),
            ));
        };
        let new_bytes = rgba_atlas_bytes(side, layers);
        self.note_peak(new_bytes);
        let tex = rgba_atlas_texture(device, side, layers, self.gpu_atlas_copy);
        let mut shelves = Shelves::new(side, layers);
        let Some(rgba_slot) = shelves.place(rw, rh) else {
            return Err(UploadError("RGBA image did not fit promoted atlas".into()));
        };
        let cov_slot = self.place(device, queue, scene, (rw, rh))?;
        if !cov_slot.present() {
            return Err(UploadError(
                "RGBA coverage plane could not be placed in the indexed atlas".into(),
            ));
        }
        self.rgba_atlas = tex;
        self.rgba_dummy = false;
        self.rgba_side = side;
        self.rgba_layers = layers;
        self.rgba_shelves = shelves;
        self.rebuild_bind_group(device);
        let resident = RgbaResident {
            slot: rgba_slot,
            tex_size: (rw, rh),
            scale: rs,
            reduced,
        };
        self.slots[id as usize] = cov_slot;
        self.sizes[id as usize] = (rw, rh);
        self.rgba_slots.insert(id, resident);
        self.write_rgba_primary(queue, scene, id, cov_slot, resident);
        Ok(())
    }

    /// Attempts to place `(w, h)` in `rgba_shelves`, growing layers or side
    /// within `rgba_budget` and `max_layers`. Returns `Ok(None)` when normal
    /// growth cannot satisfy the budget or layer limit (signaling repack).
    fn try_place_or_grow_rgba(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        (w, h): (u32, u32),
    ) -> Result<Option<Slot>, UploadError> {
        if w <= self.rgba_side && h <= self.rgba_side {
            if let Some(slot) = self.rgba_shelves.place(w, h) {
                return Ok(Some(slot));
            }
            let remaining = self.rgba_budget.saturating_sub(
                self.active_rgba_bytes()
                    .saturating_add(self.retired_bytes.rgba_bytes()),
            );
            let layer_bytes = rgba_atlas_bytes(self.rgba_side, 1);
            let grown = grown_layers_for(self.rgba_layers, self.max_layers, self.gl_backend);
            let next_layers = if grown > self.rgba_layers
                && u64::from(grown).saturating_mul(layer_bytes) <= remaining
            {
                Some(grown)
            } else {
                plan_atlas_layers(
                    self.rgba_layers.saturating_add(1),
                    self.max_layers,
                    self.gl_backend,
                    layer_bytes,
                    remaining,
                )
                .filter(|&l| l > self.rgba_layers)
            };
            if let Some(next_layers) = next_layers {
                self.grow_rgba_layers(device, queue, scene, next_layers);
                return Ok(self.rgba_shelves.place(w, h));
            }
            return Ok(None);
        }
        // Incoming image is wider or taller than current `rgba_side`: grow side
        // up to `rgba_max_side` if budget allows, packing first to pick the
        // minimal layer count needed.
        let need_side = w.max(h).next_power_of_two().min(self.rgba_max_side);
        if need_side < w.max(h) {
            return Ok(None);
        }
        self.grow_rgba_side(device, queue, scene, need_side, (w, h))
    }

    fn grow_rgba_layers(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        layers: u32,
    ) {
        let side = self.rgba_side;
        let old_bytes = self.active_rgba_bytes();
        let new_bytes = rgba_atlas_bytes(side, layers);
        self.note_peak(new_bytes);
        let next = rgba_atlas_texture(device, side, layers, self.gpu_atlas_copy);
        if self.gpu_atlas_copy {
            let copy_layers = self.rgba_shelves.used_layers().min(self.rgba_layers);
            if copy_layers > 0 {
                let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("map rgba atlas grow"),
                });
                for layer in 0..copy_layers {
                    encoder.copy_texture_to_texture(
                        wgpu::TexelCopyTextureInfo {
                            texture: &self.rgba_atlas,
                            mip_level: 0,
                            origin: wgpu::Origin3d {
                                x: 0,
                                y: 0,
                                z: layer,
                            },
                            aspect: wgpu::TextureAspect::All,
                        },
                        wgpu::TexelCopyTextureInfo {
                            texture: &next,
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
            for (&id, &res) in &self.rgba_slots {
                if !res.slot.present() || !rgba_resident_valid(scene, id, res) {
                    continue;
                }
                let (rw, rh) = res.tex_size;
                if res.reduced {
                    let (dw, dh, _, col) = downsample_rgba_pair(scene, id, res.scale);
                    self.stats.uploads += 1;
                    self.stats.upload_bytes += u64::from(dw) * u64::from(dh) * 4;
                    write_rgba_image(queue, &next, res.slot, dw, dh, &col);
                } else {
                    let col = &scene.images[id as usize + 1];
                    self.stats.uploads += 1;
                    self.stats.upload_bytes += u64::from(rw) * u64::from(rh) * 4;
                    write_rgba_image(queue, &next, res.slot, rw, rh, col.pixels());
                }
            }
        }
        self.retire_rgba_bytes(queue, old_bytes);
        self.rgba_shelves.set_layers(layers);
        self.rgba_atlas = next;
        self.rgba_layers = layers;
        self.rebuild_bind_group(device);
        log::info!("the RGBA atlas grew to {layers} layers of {side} × {side}");
    }

    fn grow_rgba_side(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        side: u32,
        incoming: (u32, u32),
    ) -> Result<Option<Slot>, UploadError> {
        let entries: Vec<(u32, RgbaResident)> = self
            .rgba_slots
            .iter()
            .filter(|&(&id, &r)| r.slot.present() && rgba_resident_valid(scene, id, r))
            .map(|(&id, &r)| (id, r))
            .collect();
        let rect_sizes: Vec<(u32, u32)> = entries.iter().map(|(_, r)| r.tex_size).collect();
        let (rslots, mut shelves) = pack(&rect_sizes, side, self.max_layers);
        if rslots.iter().any(|s| !s.present()) {
            return Ok(None);
        }
        let Some(incoming_slot) = shelves.place(incoming.0, incoming.1) else {
            return Ok(None);
        };
        let used = shelves.used_layers();
        let remaining = self.rgba_budget.saturating_sub(
            self.active_rgba_bytes()
                .saturating_add(self.retired_bytes.rgba_bytes()),
        );
        let Some(next_layers) = plan_atlas_layers(
            used,
            self.max_layers,
            self.gl_backend,
            rgba_atlas_bytes(side, 1),
            remaining,
        ) else {
            return Ok(None);
        };
        shelves.set_layers(next_layers);
        let old_bytes = self.active_rgba_bytes();
        let new_bytes = rgba_atlas_bytes(side, next_layers);
        self.note_peak(new_bytes);
        let next = rgba_atlas_texture(device, side, next_layers, self.gpu_atlas_copy);
        let mut updated = BTreeMap::new();
        for ((id, mut res), slot) in entries.into_iter().zip(rslots) {
            res.slot = slot;
            let (rw, rh) = res.tex_size;
            if res.reduced {
                let (dw, dh, _, col) = downsample_rgba_pair(scene, id, res.scale);
                self.stats.uploads += 1;
                self.stats.upload_bytes += u64::from(dw) * u64::from(dh) * 4;
                write_rgba_image(queue, &next, slot, dw, dh, &col);
            } else {
                let col = &scene.images[id as usize + 1];
                self.stats.uploads += 1;
                self.stats.upload_bytes += u64::from(rw) * u64::from(rh) * 4;
                write_rgba_image(queue, &next, slot, rw, rh, col.pixels());
            }
            updated.insert(id, res);
        }
        for &id in self.rgba_slots.keys() {
            if !updated.contains_key(&id) {
                let i = id as usize;
                if let Some(&old_cov) = self.slots.get(i)
                    && old_cov.present()
                {
                    self.shelves.free(old_cov, self.sizes[i].0);
                    self.slots[i] = Slot::ABSENT;
                    self.sizes[i] = (0, 0);
                }
            }
        }
        self.retire_rgba_bytes(queue, old_bytes);
        self.rgba_slots = updated;
        self.rgba_shelves = shelves;
        self.rgba_atlas = next;
        self.rgba_side = side;
        self.rgba_layers = next_layers;
        self.atlas_slot_rev = self.atlas_slot_rev.wrapping_add(1);
        self.cell_prefix = None;
        self.rebuild_bind_group(device);
        Ok(Some(incoming_slot))
    }

    /// Removes any resident RGBA entry whose current scene image is empty (0 × 0).
    fn prune_empty_rgba_residents(&mut self, scene: &Scene) {
        let empty_ids: Vec<u32> = self
            .rgba_slots
            .keys()
            .copied()
            .filter(|&id| {
                scene
                    .images
                    .get(id as usize)
                    .is_none_or(|img| img.width() == 0 || img.height() == 0)
            })
            .collect();
        for id in empty_ids {
            if let Some(old_rgba) = self.rgba_slots.remove(&id)
                && old_rgba.slot.present()
                && !self.rgba_dummy
            {
                self.rgba_shelves.free(old_rgba.slot, old_rgba.tex_size.0);
            }
            let i = id as usize;
            if let Some(&old_cov) = self.slots.get(i)
                && old_cov.present()
            {
                self.shelves.free(old_cov, self.sizes[i].0);
                self.slots[i] = Slot::ABSENT;
                self.sizes[i] = (0, 0);
            }
        }
    }

    /// Repacks all resident RGBA primaries (plus `incoming`) **in place** onto
    /// the already-allocated `rgba_atlas` texture by stepping down HD densities
    /// (`<= render_scale`, down to `1×`), avoiding any extra GPU allocation.
    fn repack_rgba_in_place(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        incoming: u32,
    ) -> Result<bool, UploadError> {
        self.prune_empty_rgba_residents(scene);
        let mut all_ids: Vec<u32> = self.rgba_slots.keys().copied().collect();
        if !all_ids.contains(&incoming)
            && scene
                .images
                .get(incoming as usize)
                .is_some_and(|img| img.width() > 0 && img.height() > 0)
        {
            all_ids.push(incoming);
        }
        if all_ids.is_empty() {
            return Ok(true);
        }
        let max_cap = (self.render_scale as u8).clamp(1, 4);
        for cap in (1..=max_cap).rev() {
            let mut planned = Vec::with_capacity(all_ids.len());
            let mut ok = true;
            for &id in &all_ids {
                let Some(res) = desired_rgba_resident(scene, id, self.rgba_side, cap) else {
                    ok = false;
                    break;
                };
                planned.push((id, res));
            }
            if !ok {
                continue;
            }
            let rect_sizes: Vec<(u32, u32)> =
                planned.iter().map(|&(_, (w, h, _, _))| (w, h)).collect();
            let (rslots, mut shelves) = pack(&rect_sizes, self.rgba_side, self.rgba_layers);
            if rslots.iter().any(|s| !s.present()) {
                continue;
            }
            shelves.set_layers(self.rgba_layers);
            // Free old coverage slots for every repacked primary before re-placing.
            for &id in &all_ids {
                let old_cov = self.slots[id as usize];
                if old_cov.present() {
                    self.shelves.free(old_cov, self.sizes[id as usize].0);
                }
                self.slots[id as usize] = Slot::ABSENT;
                self.sizes[id as usize] = (0, 0);
            }
            self.rgba_shelves = shelves;
            self.rgba_slots.clear();
            for ((id, (rw, rh, rs, reduced)), rgba_slot) in planned.into_iter().zip(rslots) {
                let cov_slot = self.place(device, queue, scene, (rw, rh))?;
                if !cov_slot.present() {
                    return Err(UploadError(
                        "RGBA coverage plane could not be placed during in-place repack".into(),
                    ));
                }
                let res = RgbaResident {
                    slot: rgba_slot,
                    tex_size: (rw, rh),
                    scale: rs,
                    reduced,
                };
                self.slots[id as usize] = cov_slot;
                self.sizes[id as usize] = (rw, rh);
                self.rgba_slots.insert(id, res);
                self.write_rgba_primary(queue, scene, id, cov_slot, res);
            }
            self.atlas_slot_rev = self.atlas_slot_rev.wrapping_add(1);
            self.cell_prefix = None;
            return Ok(true);
        }
        Ok(false)
    }

    /// Last-resort repack at `1×` into a fresh `rgba_atlas` when in-place repack
    /// could not fit; returns `UploadError` if in-flight byte budget or layer
    /// limits would be exceeded.
    fn repack_rgba_fresh(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        incoming: u32,
    ) -> Result<(), UploadError> {
        self.prune_empty_rgba_residents(scene);
        let mut all_ids: Vec<u32> = self.rgba_slots.keys().copied().collect();
        if !all_ids.contains(&incoming)
            && scene
                .images
                .get(incoming as usize)
                .is_some_and(|img| img.width() > 0 && img.height() > 0)
        {
            all_ids.push(incoming);
        }
        if all_ids.is_empty() {
            return Ok(());
        }
        let mut planned = Vec::with_capacity(all_ids.len());
        let mut max_dim = 1u32;
        for &id in &all_ids {
            let Some(res) = desired_rgba_resident(scene, id, self.rgba_max_side, 1) else {
                return Err(UploadError(
                    "1x RGBA image exceeds the device texture dimension limit".into(),
                ));
            };
            max_dim = max_dim.max(res.0).max(res.1);
            planned.push((id, res));
        }
        let candidate_sides = candidate_rgba_sides(max_dim, self.rgba_max_side);
        let mut chosen = None;
        for &cside in &candidate_sides {
            if cside < max_dim {
                continue;
            }
            let rect_sizes: Vec<(u32, u32)> =
                planned.iter().map(|&(_, (w, h, _, _))| (w, h)).collect();
            let (rslots, mut shelves) = pack(&rect_sizes, cside, self.max_layers);
            if rslots.iter().any(|s| !s.present()) {
                continue;
            }
            let remaining = self.rgba_budget.saturating_sub(
                self.active_rgba_bytes()
                    .saturating_add(self.retired_bytes.rgba_bytes()),
            );
            if let Some(layers) = plan_atlas_layers(
                shelves.used_layers(),
                self.max_layers,
                self.gl_backend,
                rgba_atlas_bytes(cside, 1),
                remaining,
            ) {
                shelves.set_layers(layers);
                chosen = Some((cside, layers, shelves, rslots));
                break;
            }
        }
        let Some((side, layers, shelves, rslots)) = chosen else {
            return Err(UploadError(
                "RGBA atlas exhausted: even 1x repack exceeds GPU budget or layer limits".into(),
            ));
        };
        let old_bytes = self.active_rgba_bytes();
        let new_bytes = rgba_atlas_bytes(side, layers);
        self.note_peak(new_bytes);
        let next = rgba_atlas_texture(device, side, layers, self.gpu_atlas_copy);
        for &id in &all_ids {
            let old_cov = self.slots[id as usize];
            if old_cov.present() {
                self.shelves.free(old_cov, self.sizes[id as usize].0);
            }
            self.slots[id as usize] = Slot::ABSENT;
            self.sizes[id as usize] = (0, 0);
        }
        self.retire_rgba_bytes(queue, old_bytes);
        self.rgba_atlas = next;
        self.rgba_side = side;
        self.rgba_layers = layers;
        self.rgba_shelves = shelves;
        self.rgba_slots.clear();
        self.rebuild_bind_group(device);
        for ((id, (rw, rh, rs, reduced)), rgba_slot) in planned.into_iter().zip(rslots) {
            let cov_slot = self.place(device, queue, scene, (rw, rh))?;
            if !cov_slot.present() {
                return Err(UploadError(
                    "RGBA coverage plane could not be placed in the indexed atlas".into(),
                ));
            }
            let res = RgbaResident {
                slot: rgba_slot,
                tex_size: (rw, rh),
                scale: rs,
                reduced,
            };
            self.slots[id as usize] = cov_slot;
            self.sizes[id as usize] = (rw, rh);
            self.rgba_slots.insert(id, res);
            self.write_rgba_primary(queue, scene, id, cov_slot, res);
        }
        self.atlas_slot_rev = self.atlas_slot_rev.wrapping_add(1);
        self.cell_prefix = None;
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
            let bytes: Vec<u8> = if self.rows_true_color {
                (r..end)
                    .flat_map(|idx| row_rgb_texels(scene.row_rgb(idx)))
                    .collect()
            } else {
                scene.rows[r..end].iter().flat_map(row_texels).collect()
            };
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
        self.flush_atlas_uploads(device, queue);
        let side = self.shelves.side;
        let old_bytes = self.indexed_atlas_bytes();
        let layer_bytes = indexed_atlas_bytes_for(side, 1);
        let remaining = self
            .indexed_budget
            .saturating_sub(old_bytes.saturating_add(self.retired_bytes.indexed_bytes()));
        let grown = grown_layers_for(self.atlas_layers, self.max_layers, self.gl_backend);
        let layers = if grown > self.atlas_layers
            && u64::from(grown).saturating_mul(layer_bytes) <= remaining
        {
            grown
        } else if let Some(tight) = plan_atlas_layers(
            self.atlas_layers.saturating_add(1),
            self.max_layers,
            self.gl_backend,
            layer_bytes,
            remaining,
        ) && tight > self.atlas_layers
        {
            tight
        } else {
            return Err(UploadError(format!(
                "the atlas is full at {} layers (limit {} / budget {} bytes)",
                self.atlas_layers, self.max_layers, self.indexed_budget
            )));
        };
        self.note_peak(indexed_atlas_bytes_for(side, layers));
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
                if !slot.present() || is_colour_companion(scene, i) {
                    continue;
                }
                if let Some(&res) = self.rgba_slots.get(&(i as u32)) {
                    let (rw, rh) = res.tex_size;
                    if (rw, rh) == self.sizes[i] && rgba_resident_valid(scene, i as u32, res) {
                        if res.reduced {
                            let (dw, dh, cov, _) = downsample_rgba_pair(scene, i as u32, res.scale);
                            self.stats.uploads += 1;
                            self.stats.upload_bytes += u64::from(dw) * u64::from(dh);
                            write_image(queue, &atlas, slot, dw, dh, &cov);
                        } else {
                            let img = &scene.images[i];
                            self.stats.uploads += 1;
                            self.stats.upload_bytes += u64::from(rw) * u64::from(rh);
                            write_image(queue, &atlas, slot, rw, rh, img.pixels());
                        }
                    }
                    continue;
                }
                let img = &scene.images[i];
                // An image rewritten at another size and not yet moved is written
                // when it is.
                if (img.width(), img.height()) == self.sizes[i]
                    && img.width() > 0
                    && img.height() > 0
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
        self.retire_indexed_bytes(queue, old_bytes);
        self.shelves.set_layers(layers);
        self.atlas = atlas;
        self.atlas_layers = layers;
        self.rebuild_bind_group(device);
        log::info!("the battlefield atlas grew to {layers} layers of {side} × {side}");
        Ok(())
    }

    /// Writes a `w` × `h` image of bytes `pixels` into the atlas at `slot`.
    /// On non-GL backends, batches writes into a reusable staging buffer so
    /// frames with many new voxel/cutout images avoid allocating and freeing
    /// hundreds of tiny per-image staging buffers.
    fn write(&mut self, queue: &wgpu::Queue, slot: Slot, w: u32, h: u32, pixels: &[u8]) {
        if w == 0 || h == 0 || !slot.present() {
            return;
        }
        self.stats.uploads += 1;
        self.stats.upload_bytes += u64::from(w) * u64::from(h);
        if self.gl_backend {
            write_image(queue, &self.atlas, slot, w, h, pixels);
            return;
        }
        // WebGPU `copy_buffer_to_texture` requires 256-byte row alignment
        // (except for single-row images where `bytes_per_row` may be omitted,
        // still align buffer offset to 4 bytes / 256 bytes cleanly).
        const ALIGN: usize = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT as usize;
        let offset = (self.staging_bytes.len() + (ALIGN - 1)) & !(ALIGN - 1);
        self.staging_bytes.resize(offset, 0);
        let wu = w as usize;
        let hu = h as usize;
        let padded_bpr = if hu > 1 {
            (wu + (ALIGN - 1)) & !(ALIGN - 1)
        } else {
            wu
        };
        if padded_bpr == wu {
            self.staging_bytes.extend_from_slice(&pixels[..wu * hu]);
        } else {
            let need = offset + padded_bpr * hu;
            self.staging_bytes.resize(need, 0);
            for row in 0..hu {
                let dst = offset + row * padded_bpr;
                let src = row * wu;
                self.staging_bytes[dst..dst + wu].copy_from_slice(&pixels[src..src + wu]);
            }
        }
        self.pending_uploads
            .push((slot, w, h, offset as u64, padded_bpr as u32));
    }

    /// Hands the pending indexed-atlas images to the queue: one buffer write
    /// and one submission of its own for the batch, so they are in the atlas
    /// for whatever is submitted next and in order with the queue's other
    /// writes. The staging buffer is free again once this returns.
    fn flush_atlas_uploads(&mut self, device: &wgpu::Device, queue: &wgpu::Queue) {
        if self.pending_uploads.is_empty() {
            return;
        }
        if self.pending_uploads.len() == 1 {
            let (slot, w, h, offset, padded_bpr) = self.pending_uploads.pop().unwrap();
            let start = offset as usize;
            let hu = h as usize;
            let wu = w as usize;
            let bpr = padded_bpr as usize;
            if bpr == wu {
                write_image(
                    queue,
                    &self.atlas,
                    slot,
                    w,
                    h,
                    &self.staging_bytes[start..start + wu * hu],
                );
            } else {
                queue.write_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.atlas,
                        mip_level: 0,
                        origin: wgpu::Origin3d {
                            x: slot.x,
                            y: slot.y,
                            z: slot.layer,
                        },
                        aspect: wgpu::TextureAspect::All,
                    },
                    &self.staging_bytes[start..start + bpr * hu],
                    wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(padded_bpr),
                        rows_per_image: Some(h),
                    },
                    wgpu::Extent3d {
                        width: w,
                        height: h,
                        depth_or_array_layers: 1,
                    },
                );
            }
            self.staging_bytes.clear();
            return;
        }
        // Pad to 4-byte multiple for `queue.write_buffer`.
        let aligned_len = (self.staging_bytes.len() + 3) & !3;
        self.staging_bytes.resize(aligned_len, 0);
        let need = aligned_len as u64;
        let cap = self.staging_buf.as_ref().map_or(0, |(_, c)| *c);
        if cap < need {
            let next_cap = need.max(256 * 1024).next_power_of_two();
            let buf = device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("map atlas staging"),
                size: next_cap,
                usage: wgpu::BufferUsages::COPY_SRC | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            self.staging_buf = Some((buf, next_cap));
        }
        let (buf, _) = self.staging_buf.as_ref().expect("staging buffer allocated");
        queue.write_buffer(buf, 0, &self.staging_bytes);
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("map atlas batch upload"),
        });
        for (slot, w, h, offset, padded_bpr) in self.pending_uploads.drain(..) {
            encoder.copy_buffer_to_texture(
                wgpu::TexelCopyBufferInfo {
                    buffer: buf,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset,
                        bytes_per_row: (h > 1).then_some(padded_bpr),
                        rows_per_image: (h > 1).then_some(h),
                    },
                },
                wgpu::TexelCopyTextureInfo {
                    texture: &self.atlas,
                    mip_level: 0,
                    origin: wgpu::Origin3d {
                        x: slot.x,
                        y: slot.y,
                        z: slot.layer,
                    },
                    aspect: wgpu::TextureAspect::All,
                },
                wgpu::Extent3d {
                    width: w,
                    height: h,
                    depth_or_array_layers: 1,
                },
            );
        }
        queue.submit([encoder.finish()]);
        self.staging_bytes.clear();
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
        self.render_lit_scaled_into(
            device, queue, encoder, target, depth, scene, view, filter, q, alpha, 1,
        )
    }

    /// [`Self::render_lit_into`] at physical render density `render_scale`
    /// (`1..=4`). `target` and `depth` must have physical extent
    /// `(view.size.0 * render_scale, view.size.1 * render_scale)`.
    #[allow(clippy::too_many_arguments)]
    pub fn render_lit_scaled_into(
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
        render_scale: u32,
    ) -> usize {
        self.render_lit_scaled_opts_into(
            device,
            queue,
            encoder,
            target,
            depth,
            scene,
            view,
            filter,
            q,
            alpha,
            render_scale,
            RenderOptions::default(),
        )
    }

    /// [`Self::render_lit_scaled_into`] with presentation [`RenderOptions`].
    #[allow(clippy::too_many_arguments)]
    pub fn render_lit_scaled_opts_into(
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
        render_scale: u32,
        opts: RenderOptions,
    ) -> usize {
        let (target, target_view) = target;
        let scale = render_scale.clamp(1, 4);
        let physical = (
            view.size.0.saturating_mul(scale).max(1),
            view.size.1.saturating_mul(scale).max(1),
        );
        // Ensure both logical light-alpha and physical backdrop are sized
        // before any alpha-tag early return.
        self.set_backdrop(device, physical);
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
            render_scale: scale as i32,
            flags: opts.flags(),
            target_size: [physical.0 as i32, physical.1 as i32],
            biome_fog: scene.biome_fog.map(u32::from),
        };
        queue.write_buffer(&self.view_buffer, 0, bytemuck::bytes_of(&uniform));
        let (ox, oy) = view.origin;
        let (w, h) = (view.size.0 as i32, view.size.1 as i32);
        let filter_mask = filter.group_mask();
        // design: render (#117): the spot groups' instances, built and uploaded only when their
        // spots change; a frame picks the batches that meet its view
        let soft = opts.hidpi_spots && scale > 1;
        let spots = self.sync_spots(device, queue, scene, view, filter, filter_mask, soft);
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
            render_scale: scale,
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
        let rgba_slots = &self.rgba_slots;
        let mut items_seen = 0usize;
        let emit_item = |base: &crate::scene::Item,
                         j: i32,
                         base_index: usize,
                         obj_boundary: Option<u32>,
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
            // shadow flag in bit 4 (exclusively `Paint::Shadow`), and the
            // protection colour mask in bits 16 to 31 (replaced by additive
            // opacity when bit 15 is set).
            let (row, diamond, shade_rows, rho, tint, styled, additive_opacity) = match item.paint {
                Paint::Row(r) => (r as u32, 0u32, 0u32, 0u32, StatusTint::NONE, false, None),
                // spec: S-0010 claim 22 (a diamond has no transparent index)
                Paint::Diamond(r) => (r as u32, 1u32, 0u32, 0u32, StatusTint::NONE, false, None),
                // spec: S-0102 claim 34, F9 (the opaque drawing's mask K)
                Paint::Lit(s) => (
                    s.base,
                    u32::from(s.mask) << 16,
                    u32::from(s.rows),
                    u32::from(s.rho),
                    s.tint,
                    s.styled,
                    None,
                ),
                Paint::LitDiamond(s) => (
                    s.base,
                    1 | (u32::from(s.mask) << 16),
                    u32::from(s.rows),
                    u32::from(s.rho),
                    s.tint,
                    s.styled,
                    None,
                ),
                // spec: S-0102 claim 32 (codes 1 to 3 blend by F8)
                Paint::Translucent(s, t) => (
                    s.base,
                    t.code() << 1,
                    u32::from(s.rows),
                    u32::from(s.rho),
                    s.tint,
                    s.styled,
                    None,
                ),
                Paint::Additive(s, opacity) => (
                    s.base,
                    0u32,
                    u32::from(s.rows),
                    u32::from(s.rho),
                    s.tint,
                    s.styled,
                    Some(opacity),
                ),
                // design: render (#114): bit 4 marks a shadow
                Paint::Shadow => (0, 1 << 4, 0, 0, StatusTint::NONE, false, None),
                // spec: S-0616 claim 28 (a pixel particle's own colour, flagged by bit 3)
                Paint::Pixel(c) => (
                    (u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b),
                    1 << 3,
                    0,
                    0,
                    StatusTint::NONE,
                    false,
                    None,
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
            let (tex_w, tex_h, resident_scale, rgba_slot) =
                if let Some(&res) = rgba_slots.get(&item.image) {
                    (res.tex_size.0, res.tex_size.1, res.scale, Some(res.slot))
                } else {
                    (
                        img.width(),
                        img.height(),
                        scene.image_scale(item.image),
                        None,
                    )
                };
            let flags = flags
                | ((u32::from(resident_scale.saturating_sub(1)) & 3) << 3)
                | (u32::from(styled) << 5)
                | (u32::from(tint.rgb[0]) << 8)
                | (u32::from(tint.rgb[1]) << 16)
                | (u32::from(tint.rgb[2]) << 24);
            if item.paint.uses_image_colour()
                && let Some(&partial) = scene.colours.get(&item.image)
            {
                let Some(colour) = rgba_slot.filter(|s| s.present()) else {
                    return;
                };
                // A 4096² row texture has at most 65536 rows. Pack their
                // base and count together to leave room for the RGBA slot
                // without growing every instance or adding a sampler.
                let shaded_flag = if scene.is_shaded_palette(item.image) {
                    1u32 << 6
                } else {
                    0u32
                };
                paint = [
                    row | (shade_rows << 16),
                    diamond | (1 << 5) | shaded_flag,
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
            // Merge status tint mode (bits 7..=9), tint intensity (bits 10..=14),
            // and additive flag (bit 15) + opacity (bits 16..=31) after both
            // indexed and direct-RGBA branches. Bit 4 stays exclusively Paint::Shadow.
            paint[1] |=
                ((u32::from(tint.mode as u8) & 7) << 7) | (u32::from(tint.intensity.min(31)) << 10);
            if let Some(opacity) = additive_opacity {
                paint[1] = (paint[1] & 0xFFFF) | (1u32 << 15) | (u32::from(opacity) << 16);
            }
            out_list.push(Instance {
                image: [slot.x, slot.y, slot.layer, tex_w | (tex_h << 16)],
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
            let allow_merge = match obj_boundary {
                None => true,
                Some(min_start) => batches.last().is_some_and(|last| {
                    let nx0 = last.aabb[0].min(x0);
                    let ny0 = last.aabb[1].min(y0);
                    let nx1 = last.aabb[2].max(x1);
                    let ny1 = last.aabb[3].max(y1);
                    last.range.start >= min_start
                        && last.range.end - last.range.start < 64
                        && (nx1 - nx0) <= 384
                        && (ny1 - ny0) <= 384
                }),
            };
            match batches.last_mut() {
                Some(last)
                    if allow_merge
                        && last.copy.is_none()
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
                        None,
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
        let split_at = self.cell_prefix.as_ref().map_or(0, |p| p.instances);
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
                    Some(split_at as u32),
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
        let mut scheduled = schedule_passes(batches, &rects, &spots, view);
        // Pack object-pass instances in scheduled pass order using `self.ordered`
        // (zero per-frame heap allocation) so hoisted opaque batches in Pass 0
        // become contiguous ranges and merge into single draw calls.
        let obj_start_in_work = split_at.saturating_sub(prefix_instances);
        let mut ordered_obj = std::mem::take(&mut self.ordered);
        ordered_obj.clear();
        if obj_start_in_work < work.len() && scheduled.len() > 1 {
            let obj_len = work.len() - obj_start_in_work;
            let split_u32 = split_at as u32;
            let work_base = prefix_instances as u32;
            let packable = scheduled
                .iter()
                .flat_map(|(_, run)| run.iter())
                .all(|b| b.role.spot() || b.range.end <= split_u32 || b.range.start >= split_u32);
            debug_assert!(packable, "batch straddles cell/object boundary");
            if packable {
                if ordered_obj.capacity() < obj_len {
                    ordered_obj.reserve(obj_len - ordered_obj.len());
                }
                for (_, run) in &mut scheduled {
                    for b in run.iter_mut() {
                        if !b.role.spot() && b.range.start >= split_u32 {
                            let new_start = (split_at + ordered_obj.len()) as u32;
                            let s = (b.range.start - work_base) as usize;
                            let e = (b.range.end - work_base) as usize;
                            ordered_obj.extend_from_slice(&work[s..e]);
                            b.range = new_start..(split_at + ordered_obj.len()) as u32;
                        }
                    }
                }
                debug_assert_eq!(ordered_obj.len(), obj_len);
                if obj_start_in_work == 0 {
                    std::mem::swap(&mut work, &mut ordered_obj);
                } else {
                    work.truncate(obj_start_in_work);
                    work.extend_from_slice(&ordered_obj);
                }
            }
        }
        self.ordered = ordered_obj;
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
        let total_drawn = if prefix_instances > 0 {
            if !self.list_held {
                let mut combined = std::mem::take(&mut self.obj_list);
                combined.clear();
                combined.extend_from_slice(&self.list);
                combined.extend_from_slice(&work);
                if !combined.is_empty() {
                    queue.write_buffer(&self.instances, 0, bytemuck::cast_slice(&combined));
                    self.stats.uploads += 1;
                    self.stats.upload_bytes += std::mem::size_of_val(&combined[..]) as u64;
                }
                self.obj_list = work;
                self.spare = combined;
            } else {
                let same_obj = work
                    .iter()
                    .zip(&self.obj_list)
                    .take_while(|(a, b)| bytemuck::bytes_of(*a) == bytemuck::bytes_of(*b))
                    .count();
                self.spare = std::mem::replace(&mut self.obj_list, work);
                if same_obj < self.obj_list.len() {
                    let at =
                        ((prefix_instances + same_obj) * std::mem::size_of::<Instance>()) as u64;
                    queue.write_buffer(
                        &self.instances,
                        at,
                        bytemuck::cast_slice(&self.obj_list[same_obj..]),
                    );
                    self.stats.uploads += 1;
                    self.stats.upload_bytes +=
                        std::mem::size_of_val(&self.obj_list[same_obj..]) as u64;
                }
            }
            prefix_instances + self.obj_list.len()
        } else {
            let split = self.cell_prefix.as_ref().map_or(0, |p| p.instances);
            let same = if self.list_held {
                let n1 = self.list.len().min(work.len());
                let k = work[..n1]
                    .iter()
                    .zip(&self.list[..n1])
                    .take_while(|(a, b)| bytemuck::bytes_of(*a) == bytemuck::bytes_of(*b))
                    .count();
                if k == self.list.len() && k < work.len() {
                    k + work[k..]
                        .iter()
                        .zip(&self.obj_list)
                        .take_while(|(a, b)| bytemuck::bytes_of(*a) == bytemuck::bytes_of(*b))
                        .count()
                } else {
                    k
                }
            } else {
                0
            };
            if same < work.len() {
                let at = (same * std::mem::size_of::<Instance>()) as u64;
                queue.write_buffer(&self.instances, at, bytemuck::cast_slice(&work[same..]));
                self.stats.uploads += 1;
                self.stats.upload_bytes += std::mem::size_of_val(&work[same..]) as u64;
            }
            let total_len = work.len();
            if split > 0 && split <= total_len {
                self.obj_list.clear();
                self.obj_list.extend_from_slice(&work[split..]);
                self.list.clear();
                self.list.extend_from_slice(&work[..split]);
                self.spare = work;
            } else {
                self.obj_list.clear();
                self.spare = std::mem::replace(&mut self.list, work);
            }
            total_len
        };
        self.list_held = true;
        self.stats.items += items_seen;
        self.stats.instances += total_drawn + spots_drawn;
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
        for (mut copies, run) in scheduled {
            coalesce_copies(&mut copies);
            if copies.len() > 4 {
                bucket_copies(&mut copies);
            }
            for [x, y, cw, ch] in copies {
                let (px, py, pw, ph) = (x * scale, y * scale, cw * scale, ch * scale);
                // spec: S-0102 claim 32 (a translucent pixel blends with the already-painted
                // destination: the pixels drawn so far are copied before the item is drawn)
                encoder.copy_texture_to_texture(
                    wgpu::TexelCopyTextureInfo {
                        texture: target,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: px, y: py, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyTextureInfo {
                        texture: &self.backdrop.0,
                        mip_level: 0,
                        origin: wgpu::Origin3d { x: px, y: py, z: 0 },
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::Extent3d {
                        width: pw,
                        height: ph,
                        depth_or_array_layers: 1,
                    },
                );
                self.stats.copies += 1;
                self.stats.copied_px += u64::from(pw) * u64::from(ph);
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
        let drawn = total_drawn + spots_drawn;
        self.spot_layout = Some(spots);
        self.rects = rects;
        drawn
    }

    /// The scene's spot groups laid out for `view` (design: render
    /// (#117)): the groups it meets laid out if they are not, and the
    /// instances the spot buffer does not hold yet uploaded. `soft` marks
    /// the spots' open corners.
    #[allow(clippy::too_many_arguments)]
    fn sync_spots(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scene: &Scene,
        view: &View,
        filter: &Filter,
        filter_mask: u16,
        soft: bool,
    ) -> SpotLayout {
        let mut layout = self.spot_layout.take().unwrap_or_default();
        layout.set_soft(soft);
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
        aabb: [u32; 4],
    ) -> Self {
        Self {
            role,
            range,
            copy,
            aabb,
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

/// Coalesces a large set of backdrop copy rectangles by grouping them into
/// 256×256-pixel spatial buckets (keyed by rectangle centre) and taking the
/// tight union bounding box per bucket. Keeps copy command counts low when
/// hundreds of shadows or translucent sprites share a pass while guaranteeing
/// every original rectangle is fully covered.
fn bucket_copies(copies: &mut Vec<[u32; 4]>) {
    let mut buckets: std::collections::HashMap<u64, [u32; 4], FastCoordBuildHasher> =
        std::collections::HashMap::with_capacity_and_hasher(
            copies.len().min(64),
            Default::default(),
        );
    for &[x, y, w, h] in copies.iter() {
        let key = ((u64::from((y + h / 2) >> 8)) << 32) | u64::from((x + w / 2) >> 8);
        buckets
            .entry(key)
            .and_modify(|b| {
                let x0 = b[0].min(x);
                let y0 = b[1].min(y);
                let x1 = (b[0] + b[2]).max(x + w);
                let y1 = (b[1] + b[3]).max(y + h);
                *b = [x0, y0, x1 - x0, y1 - y0];
            })
            .or_insert([x, y, w, h]);
    }
    copies.clear();
    copies.extend(buckets.into_values());
    copies.sort_unstable_by_key(|r| (r[1], r[0]));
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

/// Exact spatial dependency pass scheduler: places each batch into the
/// earliest render pass `p` that preserves every pixel-level RAW, WAW, and WAR
/// dependency against earlier batches. Disjoint opaque and translucent runs
/// across the viewport coalesce into far fewer passes while producing
/// bit-for-bit identical colour and depth output.
fn schedule_passes(
    batches: Vec<Batch>,
    rects: &[[u32; 4]],
    spots: &SpotLayout,
    view: &View,
) -> Vec<(Vec<[u32; 4]>, Vec<Batch>)> {
    #[inline]
    fn aabb_meets(a: &[u32; 4], b: &[u32; 4]) -> bool {
        a[0] < b[2] && b[0] < a[2] && a[1] < b[3] && b[1] < a[3]
    }
    #[inline]
    fn rect_to_aabb(r: &[u32; 4]) -> [u32; 4] {
        [r[0], r[1], r[0] + r[2], r[1] + r[3]]
    }
    // 16 x 8 screen-tile bitmask (128 bits) for O(1) spatial overlap rejection
    // across viewport regions.
    let tile_w = (view.size.0.max(16) + 15) >> 4;
    let tile_h = (view.size.1.max(8) + 7) >> 3;
    let tile_mask = |a: &[u32; 4]| -> u128 {
        if a[0] >= a[2] || a[1] >= a[3] {
            return 0;
        }
        let x0 = (a[0] / tile_w).min(15);
        let x1 = ((a[2] - 1) / tile_w).min(15);
        let y0 = (a[1] / tile_h).min(7);
        let y1 = ((a[3] - 1) / tile_h).min(7);
        let row_bits: u128 = ((1u128 << (x1 - x0 + 1)) - 1) << x0;
        let mut m = 0u128;
        for y in y0..=y1 {
            m |= row_bits << (y * 16);
        }
        m
    };
    let drawn_meets = |b: &Batch, c: &[u32; 4]| -> bool {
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
    let batches_overlap = |d: &Batch, b: &Batch| -> bool {
        if !aabb_meets(&d.aabb, &b.aabb) {
            return false;
        }
        if !b.role.spot() && b.range.end - b.range.start == 1 {
            return drawn_meets(d, &rects[b.range.start as usize]);
        }
        if !d.role.spot() && d.range.end - d.range.start == 1 {
            return drawn_meets(b, &rects[d.range.start as usize]);
        }
        if !d.role.spot() && !b.role.spot() {
            let dr = &rects[d.range.start as usize..d.range.end as usize];
            let br = &rects[b.range.start as usize..b.range.end as usize];
            if dr.len().saturating_mul(br.len()) > 32 {
                return true;
            }
            return br.iter().any(|r| dr.iter().any(|x| meets(x, r)));
        }
        // Conservative fallback when a multi-instance spot batch's AABB overlaps.
        true
    };

    let mut out: Vec<(Vec<[u32; 4]>, Vec<Batch>)> = vec![(Vec::new(), Vec::new())];
    let mut pass_draw_mask: Vec<u128> = vec![0];
    let mut pass_copy_mask: Vec<u128> = vec![0];
    let mut pass_entry_masks: Vec<Vec<(u128, u128)>> = vec![Vec::new()];
    for b in batches {
        let b_draw_mask = tile_mask(&b.aabb);
        let b_copy_mask = b.copy.map_or(0u128, |c| tile_mask(&rect_to_aabb(&c)));
        let b_union_mask = b_draw_mask | b_copy_mask;
        let mut min_p: usize = usize::from(b.copy.is_some());
        // Pass 0 never needs scanning:
        // - it holds no copies (no WAR),
        // - WAW against Pass 0 requires p >= 0 (already satisfied),
        // - RAW against Pass 0 requires p >= 1 (already satisfied when copy.is_some()).
        let mut q = out.len();
        while q > 1 {
            q -= 1;
            let raw_need = q + usize::from(b.copy.is_some());
            if raw_need <= min_p {
                break;
            }
            if ((pass_draw_mask[q] & b_union_mask) | (pass_copy_mask[q] & b_draw_mask)) == 0 {
                continue;
            }
            for (d, &(d_draw_mask, d_copy_mask)) in out[q].1.iter().zip(&pass_entry_masks[q]) {
                if let Some(cb) = b.copy
                    && min_p <= q
                    && (d_draw_mask & b_copy_mask) != 0
                    && drawn_meets(d, &cb)
                {
                    min_p = q + 1;
                    break;
                }
                if min_p < q {
                    if (d_draw_mask & b_draw_mask) != 0 && batches_overlap(d, &b) {
                        min_p = q;
                    } else if let Some(cd) = d.copy
                        && (d_copy_mask & b_draw_mask) != 0
                        && drawn_meets(&b, &cd)
                    {
                        min_p = q;
                    }
                }
            }
        }
        if min_p == out.len() {
            out.push((Vec::new(), Vec::new()));
            pass_draw_mask.push(0);
            pass_copy_mask.push(0);
            pass_entry_masks.push(Vec::new());
        }
        if let Some(cb) = b.copy {
            out[min_p].0.push(cb);
            pass_copy_mask[min_p] |= b_copy_mask;
        }
        pass_draw_mask[min_p] |= b_draw_mask;
        pass_entry_masks[min_p].push((b_draw_mask, b_copy_mask));
        out[min_p].1.push(b);
    }
    out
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
#[cfg(test)]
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
const SPOT_ALPHA_BLEND: i32 = 7;

/// A spot's instance: its world pixel, bias, kind code, offset (a blended
/// spot's light-alpha pixel, a wave's source pixel) and paint.
#[inline(always)]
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
        SpotKind::AlphaBlend { rgb, alpha } => {
            (SPOT_ALPHA_BLEND, rgb_word(rgb), u32::from(alpha), (0, 0))
        }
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

    /// Whether the spot reads the target (S-0518 F7 and F8, S-0519 F8, and
    /// AlphaBlend); a blended spot's offset reads the light-alpha values, not
    /// the target.
    fn reads(&self) -> bool {
        matches!(
            self.kind(),
            SPOT_ADDITIVE | SPOT_BLENDED | SPOT_STRIKE | SPOT_ALPHA_BLEND
        )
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

/// Fast non-cryptographic integer hasher for [`PixelMarks`]'s sparse fallback
/// map (never iterated; lookup/insert only).
#[derive(Default)]
struct FastCoordHasher(u64);

impl std::hash::Hasher for FastCoordHasher {
    #[inline]
    fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 = self
                .0
                .wrapping_mul(0x517c_c1b7_2722_0a95)
                .wrapping_add(u64::from(b));
        }
    }

    #[inline]
    fn write_u64(&mut self, i: u64) {
        self.0 = (self.0 ^ i).wrapping_mul(0x517c_c1b7_2722_0a95);
    }

    #[inline]
    fn finish(&self) -> u64 {
        // The low bits of the product hold the column alone; the map picks a
        // bucket by them, so the row is folded in.
        self.0 ^ (self.0 >> 32)
    }
}

type FastCoordBuildHasher = std::hash::BuildHasherDefault<FastCoordHasher>;

/// Compact 8-byte slot in [`PixelMarks`]'s generation-stamped linear-probing
/// hash table.
#[derive(Clone, Copy, Default)]
struct ProbeSlot {
    /// Packed `((y - y0) << 16) | (x - x0)`.
    xy: u32,
    /// Generation stamp (`0` means empty).
    stamp: u16,
    /// Stored layer or spot index.
    val: u16,
}

#[derive(Clone, Copy, Default)]
enum MarkMode {
    Grid {
        x0: i32,
        y0: i32,
        w: usize,
    },
    Probe {
        x0: i32,
        y0: i32,
        mask: usize,
    },
    #[default]
    Map,
}

/// The last spot at each world pixel of a group being laid out (design:
/// render (#117)): a compact direct grid for small groups, a cache-friendly
/// generation-stamped linear-probing table for viewport-wide groups, or a
/// fallback map for ultra-wide/huge groups.
#[derive(Default)]
struct PixelMarks {
    /// Direct grid for compact groups (`area <= 65_536`, <= 256 KB).
    cells: Vec<(u16, u16)>,
    grid_gen: u16,
    /// Generation-stamped power-of-two linear-probing table (8 B/slot) for
    /// viewport-wide groups (`w, h <= 65_535`, `n < 65_535`).
    table: Vec<ProbeSlot>,
    probe_gen: u16,
    mode: MarkMode,
    /// Sparse fallback keyed by packed `((y as u32 as u64) << 32) | (x as u32 as u64)`.
    map: std::collections::HashMap<u64, u32, FastCoordBuildHasher>,
}

impl PixelMarks {
    #[inline]
    fn pack(x: i32, y: i32) -> u64 {
        (u64::from(y as u32) << 32) | u64::from(x as u32)
    }

    #[inline]
    fn pack_local(x: i32, y: i32, x0: i32, y0: i32) -> u32 {
        (((y - y0) as u32) << 16) | ((x - x0) as u32)
    }

    #[inline]
    fn probe_hash(xy: u32, mask: usize) -> usize {
        let h = xy.wrapping_mul(0x9E37_79B1);
        ((h ^ (h >> 16)) as usize) & mask
    }

    /// Starts a group of `n` spots inside world rectangle `r`.
    fn begin(&mut self, r: [i32; 4], n: usize) {
        let (w, h) = (
            i64::from(r[2]) - i64::from(r[0]),
            i64::from(r[3]) - i64::from(r[1]),
        );
        let area = w * h;
        if n < u16::MAX as usize && (0..=65_535).contains(&w) && (0..=65_535).contains(&h) {
            if area <= 65_536 {
                let area = area as usize;
                if self.cells.len() < area {
                    self.cells.resize(area, (0, 0));
                }
                self.grid_gen = self.grid_gen.wrapping_add(1);
                if self.grid_gen == 0 {
                    self.cells.fill((0, 0));
                    self.grid_gen = 1;
                }
                self.mode = MarkMode::Grid {
                    x0: r[0],
                    y0: r[1],
                    w: w as usize,
                };
            } else {
                let need = n.saturating_mul(2).next_power_of_two().max(64);
                if self.table.len() < need {
                    self.table.resize(need, ProbeSlot::default());
                }
                self.probe_gen = self.probe_gen.wrapping_add(1);
                if self.probe_gen == 0 {
                    self.table.fill(ProbeSlot::default());
                    self.probe_gen = 1;
                }
                self.mode = MarkMode::Probe {
                    x0: r[0],
                    y0: r[1],
                    mask: need - 1,
                };
            }
            return;
        }
        self.mode = MarkMode::Map;
        self.map.clear();
        if self.map.capacity() < n {
            self.map.reserve(n);
        }
    }

    /// What was last marked at pixel (x, y) in this group, if anything.
    #[inline]
    fn get(&self, x: i32, y: i32) -> Option<u32> {
        match self.mode {
            MarkMode::Grid { x0, y0, w } => {
                let c = self.cells[(y - y0) as usize * w + (x - x0) as usize];
                (c.0 == self.grid_gen).then_some(u32::from(c.1))
            }
            MarkMode::Probe { x0, y0, mask } => {
                let xy = Self::pack_local(x, y, x0, y0);
                let stamp = self.probe_gen;
                let mut i = Self::probe_hash(xy, mask);
                loop {
                    let s = self.table[i];
                    if s.stamp != stamp {
                        return None;
                    }
                    if s.xy == xy {
                        return Some(u32::from(s.val));
                    }
                    i = (i + 1) & mask;
                }
            }
            MarkMode::Map => self.map.get(&Self::pack(x, y)).copied(),
        }
    }

    #[inline]
    fn set(&mut self, x: i32, y: i32, v: u32) {
        match self.mode {
            MarkMode::Grid { x0, y0, w } => {
                self.cells[(y - y0) as usize * w + (x - x0) as usize] = (self.grid_gen, v as u16);
            }
            MarkMode::Probe { x0, y0, mask } => {
                let xy = Self::pack_local(x, y, x0, y0);
                let stamp = self.probe_gen;
                let mut i = Self::probe_hash(xy, mask);
                loop {
                    let s = &mut self.table[i];
                    if s.stamp != stamp || s.xy == xy {
                        *s = ProbeSlot {
                            xy,
                            stamp,
                            val: v as u16,
                        };
                        return;
                    }
                    i = (i + 1) & mask;
                }
            }
            MarkMode::Map => {
                self.map.insert(Self::pack(x, y), v);
            }
        }
    }

    /// Single-lookup layer assignment for [`SpotLayout::layered`]: returns 0 on
    /// first visit to `(x, y)`, otherwise `prev + u32::from(reads)`, updating
    /// the stored layer in place.
    #[inline]
    fn bump_layer(&mut self, x: i32, y: i32, reads: bool) -> u32 {
        match self.mode {
            MarkMode::Grid { x0, y0, w } => {
                let cell = &mut self.cells[(y - y0) as usize * w + (x - x0) as usize];
                let layer = if cell.0 == self.grid_gen {
                    cell.1 + u16::from(reads)
                } else {
                    0
                };
                *cell = (self.grid_gen, layer);
                u32::from(layer)
            }
            MarkMode::Probe { x0, y0, mask } => {
                let xy = Self::pack_local(x, y, x0, y0);
                let stamp = self.probe_gen;
                let mut i = Self::probe_hash(xy, mask);
                loop {
                    let s = &mut self.table[i];
                    if s.stamp != stamp {
                        *s = ProbeSlot { xy, stamp, val: 0 };
                        return 0;
                    }
                    if s.xy == xy {
                        let layer = s.val + u16::from(reads);
                        s.val = layer;
                        return u32::from(layer);
                    }
                    i = (i + 1) & mask;
                }
            }
            MarkMode::Map => match self.map.entry(Self::pack(x, y)) {
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    let layer = *e.get() + u32::from(reads);
                    e.insert(layer);
                    layer
                }
                std::collections::hash_map::Entry::Vacant(e) => {
                    e.insert(0);
                    0
                }
            },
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
    /// Whether the group holds any magnetic wave spot.
    has_wave: bool,
    /// Whether the group holds any end-marker spot.
    has_marker: bool,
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
    /// Whether instances carry their open corners
    /// ([`RenderOptions::hidpi_spots`]).
    soft: bool,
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
            let mut cover = None;
            let mut has_wave = false;
            let mut markers = 0usize;
            for s in g.spots.iter() {
                widen(&mut cover, s.x, s.y);
                match s.kind {
                    SpotKind::Wave { .. } => has_wave = true,
                    SpotKind::Marker { .. } => markers += 1,
                    _ => {}
                }
            }
            debug_assert!(
                markers == 0 || markers == g.spots.len(),
                "end markers in a group of their own"
            );
            e.cover = cover;
            e.has_wave = has_wave;
            e.has_marker = markers > 0;
            e.laid = None;
        }
        self.dropped += dropped;
        // design: perf (#552): once the runs given up hold more than half the instances, every
        // group is laid out anew as views meet it
        if self.dropped * 2 > self.instances.len() {
            self.clear();
        }
    }

    /// Gives up every run, so that every group is laid out anew.
    fn clear(&mut self) {
        self.instances.clear();
        self.batches.clear();
        self.uploaded = 0;
        self.dropped = 0;
        for e in &mut self.entries {
            e.laid = None;
        }
    }

    /// Whether instances carry their open corners from now on.
    fn set_soft(&mut self, soft: bool) {
        if self.soft != soft {
            self.soft = soft;
            self.clear();
        }
    }

    /// Marks the open corners of the instances from `start` on, the group
    /// just laid out inside `cover`: bit 24 the top left, 25 the top right,
    /// 26 the bottom left and 27 the bottom right, set when none of the
    /// three pixels around that corner is a spot of the group.
    fn open_corners(&mut self, start: usize, cover: &WorldRect) {
        let marks = &self.marks;
        let taken = |x: i32, y: i32| {
            (cover[0]..cover[2]).contains(&x)
                && (cover[1]..cover[3]).contains(&y)
                && marks.get(x, y).is_some()
        };
        for inst in &mut self.instances[start..] {
            let [x, y, ..] = inst.place;
            let l = taken(x - 1, y);
            let r = taken(x + 1, y);
            let t = taken(x, y - 1);
            let b = taken(x, y + 1);
            let mut bits = 0i32;
            if !l && !t && !taken(x - 1, y - 1) {
                bits |= 1 << 24;
            }
            if !r && !t && !taken(x + 1, y - 1) {
                bits |= 1 << 25;
            }
            if !l && !b && !taken(x - 1, y + 1) {
                bits |= 1 << 26;
            }
            if !r && !b && !taken(x + 1, y + 1) {
                bits |= 1 << 27;
            }
            inst.place[3] |= bits;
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
            let start = self.instances.len();
            let has_wave = e.has_wave;
            let has_marker = e.has_marker;
            if has_wave {
                self.split(cover, &g.spots);
            } else {
                self.marks.begin(cover, g.spots.len());
                self.layered(&g.spots);
            }
            if self.soft {
                self.open_corners(start, &cover);
            }
            // design: render (#448): end markers come in groups of their own, drawn with no depth
            // test (S-0519 claim 27)
            if has_marker {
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
    fn split(&mut self, group_cover: [i32; 4], spots: &[Spot]) {
        // Fast path: magnetic waves generated in row-major order have strictly
        // increasing `(y, x)`, so every pixel is unique and `PixelMarks` is
        // unnecessary. Fall back to `PixelMarks` lazily if order ever breaks.
        let mut start = self.instances.len();
        let mut first = 0;
        let mut cover: Option<[i32; 4]> = None;
        let mut reads: Option<[i32; 4]> = None;
        let mut wave = false;
        // The open corners are read from the marks.
        let mut marks_active = self.soft;
        if marks_active {
            self.marks.begin(group_cover, spots.len());
        }
        let mut prev = (i32::MIN, i32::MIN);
        for (k, s) in spots.iter().enumerate() {
            if !marks_active {
                if s.y < prev.0 || (s.y == prev.0 && s.x <= prev.1) {
                    marks_active = true;
                    self.marks.begin(group_cover, spots.len());
                    for (j, earlier) in spots[..k].iter().enumerate() {
                        self.marks.set(earlier.x, earlier.y, j as u32);
                    }
                } else {
                    prev = (s.y, s.x);
                }
            }
            if marks_active {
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
            }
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
        let n = spots.len();
        let start = self.instances.len();
        self.sorted.clear();
        self.sorted.reserve(n);
        self.layers.clear();
        self.layers.reserve(n);
        self.covers.clear();
        self.counts.clear();
        for s in spots {
            let inst = spot_instance(s);
            let reads = inst.reads();
            let layer = self.marks.bump_layer(s.x, s.y, reads);
            self.layers.push(layer);
            let l = layer as usize;
            if self.covers.len() <= l {
                self.covers.resize(l + 1, (None, None));
                self.counts.resize(l + 1, 0);
            }
            self.counts[l] += 1;
            let (cover, reads_rect) = &mut self.covers[l];
            widen(cover, s.x, s.y);
            if reads {
                widen(reads_rect, s.x, s.y);
            }
            self.sorted.push(inst);
        }
        let layers = self.covers.len();
        if layers <= 1 {
            self.instances.extend_from_slice(&self.sorted);
        } else {
            // A stable counting sort directly into `self.instances[start..]`,
            // eliminating the extra layer-count pass and final `copy_from_slice`.
            let mut at = 0u32;
            for c in &mut self.counts {
                let cnt = *c;
                *c = at;
                at += cnt;
            }
            self.instances.resize(start + n, SpotInstance::zeroed());
            let dst = &mut self.instances[start..];
            for (inst, &l) in self.sorted.iter().zip(&self.layers) {
                let slot = &mut self.counts[l as usize];
                dst[*slot as usize] = *inst;
                *slot += 1;
            }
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
                let aabb = [
                    (b.cover[0].max(v[0]) - v[0]) as u32,
                    (b.cover[1].max(v[1]) - v[1]) as u32,
                    (b.cover[2].min(v[2]) - v[0]) as u32,
                    (b.cover[3].min(v[3]) - v[1]) as u32,
                ];
                batches.push(Batch::spot(role, b.range.clone(), copy, bi as u32, aabb));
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
    /// Ensures the physical backdrop texture matches `size` independently of
    /// `self.alpha` (which stays at 1× logical view dimensions).
    fn set_backdrop(&mut self, device: &wgpu::Device, size: (u32, u32)) {
        let size = (size.0.max(1), size.1.max(1));
        if self.backdrop.1 == size {
            return;
        }
        self.backdrop = (backdrop_texture(device, size), size);
        self.rebuild_bind_group(device);
    }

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
            self.alpha = (t, size);
            self.rebuild_bind_group(device);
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

/// The texels of palette row `row`, as the row texture holds them (canonical 5-6-5).
fn row_texels(row: &[u16; 256]) -> impl Iterator<Item = u8> + '_ {
    row.iter().flat_map(|&c| {
        let (r, g, b) = expand565(c);
        [r, g, b, 255]
    })
}

/// The texels of a full 24-bit RGB palette row.
fn row_rgb_texels(row: [glasnost_fmt::image::Rgb8; 256]) -> impl Iterator<Item = u8> {
    row.into_iter().flat_map(|c| [c.r, c.g, c.b, 255])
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
    true_color: bool,
) -> Result<(wgpu::Texture, u32), UploadError> {
    let (rows_per_column, columns) = row_layout(scene.rows.len(), side)
        .ok_or_else(|| UploadError("too many palette rows".into()))?;
    let mut row_bytes = vec![0u8; (columns * 256 * rows_per_column * 4) as usize];
    for r in 0..scene.rows.len() {
        let (col, y) = (r as u32 / rows_per_column, r as u32 % rows_per_column);
        let at = ((y * columns * 256 + col * 256) * 4) as usize;
        if true_color {
            for (to, from) in row_bytes[at..at + 256 * 4]
                .iter_mut()
                .zip(row_rgb_texels(scene.row_rgb(r)))
            {
                *to = from;
            }
        } else {
            for (to, from) in row_bytes[at..at + 256 * 4]
                .iter_mut()
                .zip(row_texels(&scene.rows[r]))
            {
                *to = from;
            }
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

/// An empty direct-colour `Rgba8Uint` atlas texture of `layers` layers of
/// `side` × `side`.
fn rgba_atlas_texture(
    device: &wgpu::Device,
    side: u32,
    layers: u32,
    copy_src: bool,
) -> wgpu::Texture {
    let mut usage = wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST;
    if copy_src {
        usage |= wgpu::TextureUsages::COPY_SRC;
    }
    device.create_texture(&wgpu::TextureDescriptor {
        label: Some("map rgba atlas"),
        size: wgpu::Extent3d {
            width: side,
            height: side,
            depth_or_array_layers: layers,
        },
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8Uint,
        usage,
        view_formats: &[],
    })
}

/// Writes a `w` × `h` RGBA8 texel rectangle (`4 * w` bytes per row) into
/// `atlas` at `slot`.
fn write_rgba_image(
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
            bytes_per_row: Some(w * 4),
            rows_per_image: Some(h),
        },
        wgpu::Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
    );
}

/// The map pass's bind group.
#[allow(clippy::too_many_arguments)]
fn bind_group(
    device: &wgpu::Device,
    layout: &wgpu::BindGroupLayout,
    view_buffer: &wgpu::Buffer,
    atlas: &wgpu::Texture,
    rows: &wgpu::Texture,
    alpha: &wgpu::Texture,
    backdrop: &wgpu::Texture,
    rgba_atlas: &wgpu::Texture,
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
            wgpu::BindGroupEntry {
                binding: 5,
                resource: wgpu::BindingResource::TextureView(&rgba_atlas.create_view(
                    &wgpu::TextureViewDescriptor {
                        dimension: Some(wgpu::TextureViewDimension::D2Array),
                        ..Default::default()
                    },
                )),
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
            Batch::spot(Role::Spot, 3..4, Some(rects[3]), 0, aabb(rects[3])),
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
            vec![Batch::spot(
                Role::Spot,
                0..1,
                Some(rects[0]),
                0,
                aabb(rects[0]),
            )],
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

    #[test]
    fn view_uniform_is_64_bytes_with_wgsl_offsets() {
        assert_eq!(std::mem::size_of::<ViewUniform>(), 64);
        assert_eq!(std::mem::offset_of!(ViewUniform, render_scale), 32);
        assert_eq!(std::mem::offset_of!(ViewUniform, flags), 36);
        assert_eq!(std::mem::offset_of!(ViewUniform, target_size), 40);
        assert_eq!(std::mem::offset_of!(ViewUniform, biome_fog), 48);
    }

    #[test]
    fn gl_layer_helpers_avoid_multiples_of_six() {
        assert_eq!(safe_max_layers(256, true), 256);
        assert_eq!(safe_max_layers(24, true), 23);
        assert_eq!(safe_max_layers(6, true), 5);
        assert_eq!(safe_layers(6, 256, true), 7);
        assert_eq!(safe_layers(6, 6, true), 5);
        assert_eq!(safe_layers(1, 256, true), 2);
        assert_eq!(grown_layers_for(4, 256, true), 7);
        assert_eq!(grown_layers_for(8, 256, true), 13);
        assert_eq!(grown_layers_for(4, 6, true), 5);
        assert_eq!(grown_layers_for(4, 256, false), 6);
    }

    #[test]
    fn candidate_rgba_sides_includes_intermediate_powers_of_two() {
        assert_eq!(candidate_rgba_sides(64, 4096), vec![1024, 64, 2048, 4096]);
        assert_eq!(candidate_rgba_sides(1200, 4096), vec![2048, 4096]);
        assert_eq!(candidate_rgba_sides(3000, 4096), vec![4096]);
        assert_eq!(candidate_rgba_sides(32, 64), vec![64, 32]);
        assert_eq!(candidate_rgba_sides(300, 3000), vec![1024, 512, 2048, 3000]);
    }

    /// Exercises GL/WebGL2-mode atlas growth (`gl_backend = true`,
    /// `gpu_atlas_copy = false`) across the 4 -> 6 -> 7 layer boundary for
    /// BOTH the `R8Uint` indexed atlas and the `Rgba8Uint` direct-colour
    /// atlas, verifying `layers % 6 != 0` at every step and exact CPU parity.
    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn gl_mode_grows_indexed_and_rgba_atlases_across_six_layer_boundary() {
        use crate::compose::DEPTH_REFERENCE;
        use crate::gpu::{self, SharedGpuError};
        use crate::offscreen::read_texture;
        use crate::scene::{Group, Item};
        use glasnost_fmt::image::IndexedImage;

        let required = std::env::var("GLASNOST_REQUIRE_GPU").is_ok_and(|v| v == "1");
        let (device, queue) = match gpu::shared_device() {
            Ok(g) => (g.device, g.queue),
            Err(SharedGpuError::NoAdapter(e)) if !required => {
                eprintln!("skipping: {e} (set GLASNOST_REQUIRE_GPU=1 to make this fatal)");
                return;
            }
            Err(SharedGpuError::NoAdapter(e)) => panic!("GLASNOST_REQUIRE_GPU=1 but {e}"),
            Err(e) => panic!("device opens: {e}"),
        };

        let mut s = Scene::default();
        s.add_row(std::array::from_fn(|i| {
            (i as u16).wrapping_mul(2971).wrapping_add(17)
        }));
        let init_idx = s.add_image(IndexedImage::new(32, 32, vec![5; 32 * 32]).unwrap());
        let init_rgba = s
            .add_rgba(32, 32, [200, 40, 80, 255].repeat(32 * 32), None)
            .unwrap();

        let mut r = MapRenderer::with_side_and_budget(
            &device,
            &queue,
            &s,
            COLOR_FORMAT,
            64,
            16 * 1024 * 1024,
            Arc::new(RetiredAtlasBytes::new()),
            1,
        )
        .expect("scene uploads");
        // Force GL-mode re-upload and non-multiple-of-6 layer growth.
        r.gl_backend = true;
        r.gpu_atlas_copy = false;
        r.max_layers = safe_max_layers(device.limits().max_texture_array_layers, true);

        let mut idx_ids = vec![init_idx];
        let mut rgba_ids = vec![init_rgba];
        let mut idx_history = vec![r.atlas_use().layers];
        let mut rgba_history = vec![r.atlas_use().rgba_layers];
        assert_ne!(r.atlas_use().layers % 6, 0);
        assert_ne!(r.atlas_use().rgba_layers % 6, 0);

        // Each 64x64 layer holds four 32x32 sprites; adding 24 RGBA sprites
        // drives `rgba_layers` from 2 -> 4 -> 7, and adding 24 indexed sprites
        // (plus RGBA coverage planes) drives `layers` well past 4 -> 7 too.
        for k in 1..26u32 {
            let px: Vec<u8> = (0..32 * 32)
                .map(|j| (((j as u32 + k * 13) % 250) + 1) as u8)
                .collect();
            idx_ids.push(s.add_image(IndexedImage::new(32, 32, px).unwrap()));
            let rgba: Vec<u8> = (0..32 * 32)
                .flat_map(|j| {
                    [
                        ((k * 19 + j as u32) % 256) as u8,
                        ((k * 37 + j as u32 * 3) % 256) as u8,
                        ((255 - k * 7) % 256) as u8,
                        255,
                    ]
                })
                .collect();
            rgba_ids.push(s.add_rgba(32, 32, rgba, None).unwrap());
            // Mid-growth, also resize one existing RGBA sprite to exercise
            // GL re-upload with pre-pass eviction.
            if k == 12 {
                s.put_rgba(
                    Some(rgba_ids[2]),
                    16,
                    16,
                    [40, 240, 120, 255].repeat(16 * 16),
                    None,
                )
                .unwrap();
            }
            r.sync(&device, &queue, &s).expect("GL growth sync");
            let u = r.atlas_use();
            assert_ne!(
                u.layers % 6,
                0,
                "indexed layers {} is multiple of 6",
                u.layers
            );
            assert_ne!(
                u.rgba_layers % 6,
                0,
                "RGBA layers {} is multiple of 6",
                u.rgba_layers
            );
            if *idx_history.last().unwrap() != u.layers {
                idx_history.push(u.layers);
            }
            if *rgba_history.last().unwrap() != u.rgba_layers {
                rgba_history.push(u.rgba_layers);
            }
        }

        assert!(
            r.atlas_use().layers >= 7,
            "indexed layers should cross 4 -> 7: {idx_history:?}"
        );
        assert!(
            r.atlas_use().rgba_layers >= 7,
            "RGBA layers should cross 4 -> 7: {rgba_history:?}"
        );
        assert!(
            rgba_history.windows(2).any(|w| w == [4, 7]),
            "RGBA layers must jump 4 -> 7 skipping 6: {rgba_history:?}"
        );
        assert!(
            idx_history.iter().all(|&l| l % 6 != 0) && rgba_history.iter().all(|&l| l % 6 != 0),
            "no layer count may be a multiple of 6: idx={idx_history:?} rgba={rgba_history:?}"
        );

        // Place items from early, resized, and late layers (both indexed & RGBA).
        let flat = |image: u32, x: i32, y: i32| Item {
            image,
            x,
            y,
            test: DepthTest::Ignore,
            depth: ItemDepth::Profile {
                profile: Profile::Flat,
                bias: 0,
                companion: None,
            },
            paint: Paint::Row(0),
            group: Group::Buildings,
            provisional: false,
            object: None,
            stack: None,
        };
        for (slot_i, &id) in [idx_ids[0], idx_ids[10], *idx_ids.last().unwrap()]
            .iter()
            .enumerate()
        {
            s.items.push(flat(id, (slot_i as i32) * 32, 0));
        }
        for (slot_i, &id) in [
            rgba_ids[0],
            rgba_ids[2],
            rgba_ids[12],
            *rgba_ids.last().unwrap(),
        ]
        .iter()
        .enumerate()
        {
            s.items.push(flat(id, (slot_i as i32) * 32, 32));
        }

        let size = (128u32, 64u32);
        let view = View {
            origin: (0, 0),
            size,
            reference: DEPTH_REFERENCE,
        };
        let filter = Filter::default();
        let q = ComposeQuirks::default();
        let cpu = s.compose(&view, &filter, &q).to_rgba();
        let (color, depth) = targets(&device, size, COLOR_FORMAT);
        let mut encoder = device.create_command_encoder(&Default::default());
        r.render(
            &device,
            &queue,
            &mut encoder,
            &color,
            &depth.create_view(&Default::default()),
            &s,
            &view,
            &filter,
            &q,
        );
        queue.submit([encoder.finish()]);
        let gpu = read_texture(&device, &queue, &color, size.0, size.1);
        let differing = cpu
            .chunks(4)
            .zip(gpu.chunks(4))
            .filter(|(a, b)| a[..3] != b[..3])
            .count();
        assert_eq!(
            differing, 0,
            "GL-mode atlas growth must match CPU pixel-for-pixel"
        );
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
        let alpha_blend = spot_instance(&Spot {
            x: 3,
            y: 4,
            bias: -2,
            kind: SpotKind::AlphaBlend {
                rgb: [10, 20, 30],
                alpha: 180,
            },
        });
        assert_eq!(
            (alpha_blend.kind(), alpha_blend.offset(), alpha_blend.paint),
            (SPOT_ALPHA_BLEND, (0, 0), [rgb_word([10, 20, 30]), 180])
        );
        assert!(alpha_blend.reads());
    }

    #[test]
    fn plan_atlas_layers_cold_exact_fit_and_gl_multiple_of_six() {
        let layer_16m = 4096u64 * 4096;
        // Exact-fit 2 × 4096² = 32 MiB Wasm cap with 0 spare retry (F04 / L03).
        assert_eq!(
            plan_atlas_layers(2, 256, true, layer_16m, 32 * 1024 * 1024),
            Some(2)
        );
        // 3 layers need 48 MiB > 32 MiB -> rejected.
        assert_eq!(
            plan_atlas_layers(3, 256, true, layer_16m, 32 * 1024 * 1024),
            None
        );
        // Ample budget picks spare layers (2 + 1 = 3).
        assert_eq!(
            plan_atlas_layers(2, 256, true, layer_16m, 64 * 1024 * 1024),
            Some(3)
        );
        // GL multiple-of-6 rounding: packed 6 rounds up to 7 on GL.
        let mb = 1024u64 * 1024;
        assert_eq!(plan_atlas_layers(6, 256, true, mb, 6 * mb), None);
        assert_eq!(plan_atlas_layers(6, 256, true, mb, 7 * mb), Some(7));
        // If max_layers is 6 on GL, safe_layers(6, 6, true) = 5 < packed 6 -> rejected.
        assert_eq!(plan_atlas_layers(6, 6, true, mb, 100 * mb), None);
        // Non-GL allows 6 layers cleanly.
        assert_eq!(plan_atlas_layers(6, 256, false, mb, 6 * mb), Some(6));
    }

    #[test]
    fn retired_atlas_bytes_tracks_dual_counters_epoch_and_wake() {
        let retired = RetiredAtlasBytes::new();
        let wakes = Arc::new(AtomicU64::new(0));
        let wakes_cb = Arc::clone(&wakes);
        retired.set_wake_callback(Some(Arc::new(move || {
            wakes_cb.fetch_add(1, Ordering::Relaxed);
        })));
        retired.rgba.fetch_add(4096, Ordering::Relaxed);
        retired.indexed.fetch_add(2048, Ordering::Relaxed);
        assert_eq!(retired.rgba_bytes(), 4096);
        assert_eq!(retired.indexed_bytes(), 2048);
        assert_eq!(retired.total_bytes(), 6144);
        assert_eq!(retired.completed_epoch(), 0);

        retired.finish_retire(4096, 2048);
        assert_eq!(retired.rgba_bytes(), 0);
        assert_eq!(retired.indexed_bytes(), 0);
        assert_eq!(retired.total_bytes(), 0);
        assert_eq!(retired.completed_epoch(), 1);
        assert_eq!(wakes.load(Ordering::Relaxed), 1);
    }

    /// The HiDPI look rounds off the corners no other spot of the group
    /// touches, in a group with a wave too, whose spots in row order need no
    /// marks otherwise.
    #[test]
    fn a_wave_groups_open_corners_are_those_its_spots_leave() {
        let wave = SpotKind::Wave {
            shift: (0, 0),
            k: 130,
        };
        let line = SpotKind::Additive { rgb: [9, 9, 9] };
        // In row order: a 3 x 2 block, a pixel at its corner, one far off.
        let places = [
            (4, 4, wave),
            (5, 4, line),
            (6, 4, wave),
            (4, 5, line),
            (5, 5, wave),
            (6, 5, line),
            (7, 6, line),
            (12, 9, wave),
        ];
        let spots: Vec<Spot> = places
            .iter()
            .map(|&(x, y, kind)| Spot {
                x,
                y,
                bias: 0,
                kind,
            })
            .collect();
        let group = |spots: Vec<Spot>| SpotGroup {
            at: 0,
            group: crate::scene::Group::Effects,
            provisional: false,
            spots: Arc::new(spots),
        };
        let mut scene = Scene::default();
        // A group laid out before, whose marks must not be read for the next.
        let filled = (0..12).flat_map(|y| (0..16).map(move |x| (x, y)));
        scene.spots.push(group(
            filled
                .map(|(x, y)| Spot {
                    x,
                    y,
                    bias: 0,
                    kind: line,
                })
                .collect(),
        ));
        scene.spots.push(group(spots.clone()));
        let view = View {
            origin: (0, 0),
            size: (64, 64),
            reference: crate::compose::DEPTH_REFERENCE,
        };
        let filter = Filter::default();
        let mut layout = SpotLayout::default();
        layout.set_soft(true);
        layout.sync(&scene);
        layout.lay_out_view(&scene, &view, &filter, filter.group_mask());
        let laid = &layout.instances[layout.instances.len() - spots.len()..];
        let taken = |x: i32, y: i32| places.iter().any(|p| (p.0, p.1) == (x, y));
        for (inst, &(x, y, _)) in laid.iter().zip(&places) {
            assert_eq!((inst.place[0], inst.place[1]), (x, y));
            let mut open = 0;
            for (bit, (dx, dy)) in [(-1, -1), (1, -1), (-1, 1), (1, 1)].into_iter().enumerate() {
                if !taken(x + dx, y) && !taken(x, y + dy) && !taken(x + dx, y + dy) {
                    open |= 1 << bit;
                }
            }
            assert_eq!((inst.place[3] >> 24) & 15, open, "corners of ({x}, {y})");
        }
    }

    #[test]
    fn schedule_passes_coalesces_disjoint_runs_and_preserves_hazards() {
        let view = View {
            origin: (0, 0),
            size: (640, 480),
            reference: crate::compose::DEPTH_REFERENCE,
        };
        let spots = SpotLayout::default();
        // Two disjoint regions: left [10..60, 10..60] and right [400..450, 300..350].
        // Interleave opaque -> translucent -> opaque -> translucent across the two regions.
        // The naive linear `passes` splits into 3 passes; `schedule_passes` packs all
        // disjoint opaques into Pass 0 and both disjoint translucents into Pass 1.
        let rects = [
            [10, 10, 50, 50],   // 0: opaque left
            [10, 10, 50, 50],   // 1: translucent left (RAW on 0)
            [400, 300, 50, 50], // 2: opaque right (disjoint from 0 & 1)
            [400, 300, 50, 50], // 3: translucent right (RAW on 2)
            [10, 10, 50, 50],   // 4: translucent left again (RAW on 1 -> must be Pass 2)
        ];
        let aabb = |r: [u32; 4]| [r[0], r[1], r[0] + r[2], r[1] + r[3]];
        let batches = vec![
            Batch::item(Role::Writer, 0..1, None, aabb(rects[0])),
            Batch::item(Role::BlendReader, 1..2, Some(rects[1]), aabb(rects[1])),
            Batch::item(Role::Writer, 2..3, None, aabb(rects[2])),
            Batch::item(Role::BlendReader, 3..4, Some(rects[3]), aabb(rects[3])),
            Batch::item(Role::BlendReader, 4..5, Some(rects[4]), aabb(rects[4])),
        ];
        let sched = schedule_passes(batches, &rects, &spots, &view);
        assert_eq!(sched.len(), 3, "expected 3 passes, got {}", sched.len());
        let pass_of = |idx: u32| -> usize {
            sched
                .iter()
                .position(|(_, run)| run.iter().any(|b| b.range.start == idx))
                .expect("batch scheduled")
        };
        // Both disjoint opaques hoist into Pass 0.
        assert_eq!(pass_of(0), 0);
        assert_eq!(pass_of(2), 0);
        // Both disjoint first-layer translucents share Pass 1.
        assert_eq!(pass_of(1), 1);
        assert_eq!(pass_of(3), 1);
        // Second overlapping translucent on the left strictly follows Pass 1.
        assert_eq!(pass_of(4), 2);
        assert_eq!(sched[0].0.len(), 0);
        assert_eq!(sched[1].0.len(), 2);
        assert_eq!(sched[2].0.len(), 1);
    }

    #[test]
    fn pixel_marks_probe_and_grid_agree_with_map_and_bucket_copies_cover_all() {
        let mut marks = PixelMarks::default();
        // Exercise Grid (small rect), Probe (wide rect), and Map (huge rect) modes
        // with identical overlapping spot sequences.
        let coords = [
            (10, 10, true),
            (10, 10, true),
            (10, 10, false),
            (11, 10, true),
            (10, 10, true),
            (25, 40, false),
            (25, 40, true),
        ];
        let rects = [
            [0, 0, 100, 100],         // Grid
            [0, 0, 2000, 1000],       // Probe
            [0, 0, 100_000, 100_000], // Map fallback
        ];
        let mut results = Vec::new();
        for r in rects {
            marks.begin(r, coords.len());
            let layers: Vec<u32> = coords
                .iter()
                .map(|&(x, y, reads)| marks.bump_layer(x, y, reads))
                .collect();
            assert_eq!(marks.get(10, 10), Some(2));
            assert_eq!(marks.get(25, 40), Some(1));
            assert_eq!(marks.get(99, 99), None);
            results.push(layers);
        }
        assert_eq!(results[0], vec![0, 1, 1, 0, 2, 0, 1]);
        assert_eq!(results[0], results[1]);
        assert_eq!(results[0], results[2]);

        // Exercise u16 probe generation wraparound without stale leaks.
        marks.probe_gen = u16::MAX;
        marks.begin([0, 0, 2000, 1000], 8);
        assert_eq!(marks.get(10, 10), None);
        assert_eq!(marks.bump_layer(10, 10, true), 0);

        // `bucket_copies` must cover every original rectangle and shrink scattered copies.
        let orig: Vec<[u32; 4]> = (0..40u32)
            .map(|i| [(i % 8) * 30 + 10, (i / 8) * 30 + 10, 20, 20])
            .collect();
        let mut bucketed = orig.clone();
        bucket_copies(&mut bucketed);
        assert!(bucketed.len() < orig.len());
        for &[x, y, w, h] in &orig {
            assert!(
                bucketed.iter().any(|&[bx, by, bw, bh]| {
                    bx <= x && by <= y && bx + bw >= x + w && by + bh >= y + h
                }),
                "rect [{x}, {y}, {w}, {h}] not covered"
            );
        }
    }
}
