//! Pillar 4 terrain tileset & biome synthesis, exact F3 slope depth planes,
//! cliff drops, ambiance grading, and preview tinting.
//!
//! Strictly presentation-only: never alters simulation cells, `.map` bytes,
//! `map_id`, or multiplayer content hashes.

use std::collections::BTreeMap;

use glasnost_convert::theater::Catalogue;
use glasnost_fmt::image::{IndexedImage, Palette, Rgb8};
use glasnost_map::terrain::land;
use glasnost_map::{Cell, CellXY};
use glasnost_render::compose::{self, DIAMOND_WIDTH, Shade, StatusTint, TintMode};
use glasnost_render::projection::{cell_top, height_lift};
use glasnost_render::scene::Scene;

use crate::art::GpuDegradeTier;
use crate::game::mod_tileset::{
    Biome, BiomeAmbiance, PropSpec, TerrainLayer, TerrainMode, TerrainRole,
};

/// Logical tile diamond box height in pixels (rows `0..29` inside diamond, row `29` transparent).
pub(crate) const DIAMOND_BOX_H: u32 = 30;
/// Logical tile diamond box width in pixels.
pub(crate) const DIAMOND_BOX_W: u32 = DIAMOND_WIDTH as u32;
/// Number of legal terrain slope shapes (`0..=20`).
pub(crate) const SLOPE_COUNT: usize = 21;

/// Fixed CPU bytes reserved for the shared emergency `1×` diamond (`60×30 × 5`).
pub(crate) const EMERGENCY_DIAMOND_BYTES: usize =
    (DIAMOND_BOX_W as usize) * (DIAMOND_BOX_H as usize) * 5;
/// Fixed CPU bytes reserved for all 21 `60×30` slope F3 depth planes (`21 × 1,800`).
#[cfg(test)]
pub(crate) const ALL_SLOPE_DEPTH_BYTES: usize =
    SLOPE_COUNT * (DIAMOND_BOX_W as usize) * (DIAMOND_BOX_H as usize);

#[cfg(target_arch = "wasm32")]
pub(crate) const DEFAULT_TILESET_CPU_CAP: usize = 32 * 1024 * 1024;
#[cfg(not(target_arch = "wasm32"))]
pub(crate) const DEFAULT_TILESET_CPU_CAP: usize = 64 * 1024 * 1024;

/// Checked tileset membership (Section 4.3): rejects negative tiles (`UNSET = -1`,
/// `UNSET_DESTROYABLE_CLIFF = -2`) and resolves `cat.locate(role_start)` to test
/// `t >= set.first && t < set.first + set.count` (falling back to `t == role_start`).
pub(crate) fn in_role_set(cat: &Catalogue, t: i32, role_start: i32) -> bool {
    if t < 0 || role_start < 0 {
        return false;
    }
    if let Some((set, _)) = cat.locate(role_start) {
        t >= set.first && t < set.first + set.count
    } else {
        t == role_start
    }
}

/// Resolves a cell's base terrain role in strict 10-role descending precedence
/// `Bridge > Cliff > Ramp > Water > Shore > Road > Sand > Green > Rough > Clear`
/// using `cell.slope` directly so ramps resolve even when no TMP file is present (L10).
pub(crate) fn resolve_base_role(
    cat: &Catalogue,
    cell: &Cell,
    has_positive_cliff_drop: bool,
) -> TerrainRole {
    let t = cell.tile;
    let r = &cat.roles;
    let land_code = cell.land;

    // 1. Bridge
    if in_role_set(cat, t, r.bridge)
        || in_role_set(cat, t, r.wooden_bridge)
        || in_role_set(cat, t, r.water_bridge)
    {
        return TerrainRole::Bridge;
    }
    // 2. Cliff
    if in_role_set(cat, t, r.cliff)
        || in_role_set(cat, t, r.destroyable_cliff)
        || (land_code == land::ROCK && has_positive_cliff_drop)
    {
        return TerrainRole::Cliff;
    }
    // 3. Ramp (uses cell.slope != 0 directly even when TMP is absent, L10)
    if in_role_set(cat, t, r.ramp) || in_role_set(cat, t, r.smooth_ramp) || cell.slope != 0 {
        return TerrainRole::Ramp;
    }
    // 4. Water
    if land_code == land::WATER
        || in_role_set(cat, t, r.water)
        || r.waterfalls.iter().any(|&wf| in_role_set(cat, t, wf))
    {
        return TerrainRole::Water;
    }
    // 5. Shore
    if land_code == land::BEACH || in_role_set(cat, t, r.shore) {
        return TerrainRole::Shore;
    }
    // 6. Road
    if land_code == land::ROAD
        || land_code == land::RAILROAD
        || in_role_set(cat, t, r.pave_ground)
        || in_role_set(cat, t, r.pave_transition)
        || in_role_set(cat, t, r.misc_pave)
        || in_role_set(cat, t, r.paved_road)
        || in_role_set(cat, t, r.median)
    {
        return TerrainRole::Road;
    }
    // 7. Sand
    if in_role_set(cat, t, r.sand_ground) || in_role_set(cat, t, r.sand_transition) {
        return TerrainRole::Sand;
    }
    // 8. Green
    if in_role_set(cat, t, r.green_ground) || in_role_set(cat, t, r.green_transition) {
        return TerrainRole::Green;
    }
    // 9. Rough
    if land_code == land::ROUGH
        || in_role_set(cat, t, r.rough_ground)
        || in_role_set(cat, t, r.rough_transition)
    {
        return TerrainRole::Rough;
    }
    // 10. Clear
    TerrainRole::Clear
}

/// Restricted shore-eligible dry roles: `{ Shore, Sand, Green, Rough, Clear }` ONLY.
#[inline]
pub(crate) fn is_shore_eligible(role: TerrainRole) -> bool {
    matches!(
        role,
        TerrainRole::Shore
            | TerrainRole::Sand
            | TerrainRole::Green
            | TerrainRole::Rough
            | TerrainRole::Clear
    )
}

/// Resolves `(primary_role, secondary_role)` for a cell given its `base_role`
/// and 4-bit cardinal `water_mask` (`N=1, E=2, S=4, W=8`).
pub(crate) fn resolve_layer_roles(
    biome: &Biome,
    base_role: TerrainRole,
    water_mask: u8,
) -> (Option<TerrainRole>, Option<TerrainRole>) {
    if !is_shore_eligible(base_role) {
        let primary = if biome.terrain.get(base_role).is_some() {
            Some(base_role)
        } else if matches!(
            base_role,
            TerrainRole::Bridge | TerrainRole::Ramp | TerrainRole::Road
        ) && biome.terrain.clear().is_some()
        {
            Some(TerrainRole::Clear)
        } else {
            None
        };
        return (primary, None);
    }

    let primary = if (base_role == TerrainRole::Shore || water_mask != 0)
        && biome.terrain.shore().is_some()
    {
        Some(TerrainRole::Shore)
    } else if base_role != TerrainRole::Shore && biome.terrain.get(base_role).is_some() {
        Some(base_role)
    } else if biome.terrain.clear().is_some() {
        Some(TerrainRole::Clear)
    } else {
        None
    };

    let secondary = primary.and_then(|pr| {
        let layer = biome.terrain.get(pr)?;
        (water_mask != 0 && layer.shore_blend > 0.0 && biome.terrain.water().is_some())
            .then_some(TerrainRole::Water)
    });
    (primary, secondary)
}

/// Computes the exact logical `60×30` F3 backmost-sample depth plane for `slope in 0..=20`
/// (Section 4.3, J02, K02, N05, O08).
pub(crate) fn synthesize_slope_depth_plane(slope: u8) -> IndexedImage {
    let slope = if usize::from(slope) < SLOPE_COUNT {
        slope
    } else {
        0
    };
    let mut min_off = [[None::<i32>; DIAMOND_BOX_W as usize]; DIAMOND_BOX_H as usize];
    for ry in 0..=255i32 {
        for rx in 0..=255i32 {
            let z = glasnost_sim::surface::surface_height(0, slope, rx, ry, false);
            let lift = height_lift(z);
            let unlifted_off = (15 * (rx + ry)) / 256;
            let ly = unlifted_off - lift;
            let dx = 30 * (rx - ry);
            let lx_floor = 30 + dx.div_euclid(256);
            let lx_ceil = 30 - (-dx).div_euclid(256);
            for lx in [lx_floor, lx_ceil] {
                if compose::in_diamond(lx, ly) {
                    let slot = &mut min_off[ly as usize][lx as usize];
                    *slot = Some(slot.map_or(unlifted_off, |cur| cur.min(unlifted_off)));
                }
            }
        }
    }
    let mut pixels = vec![0u8; (DIAMOND_BOX_W * DIAMOND_BOX_H) as usize];
    for ly in 0..DIAMOND_BOX_H as i32 {
        for lx in 0..DIAMOND_BOX_W as i32 {
            if compose::in_diamond(lx, ly) {
                let off = min_off[ly as usize][lx as usize].unwrap_or(ly);
                let e = (30 - off).clamp(0, 255) as u8;
                pixels[(ly as u32 * DIAMOND_BOX_W + lx as u32) as usize] = e;
            }
        }
    }
    IndexedImage::new(DIAMOND_BOX_W, DIAMOND_BOX_H, pixels).expect("60x30 slope depth")
}

/// Exact static `palette_saturation` + `ground_tint` RGB transform (identity at `1.0` & `[1,1,1]`).
#[inline]
pub(crate) fn apply_ambiance_to_rgb(rgb: [u8; 3], ambiance: &BiomeAmbiance) -> [u8; 3] {
    let luma = ((i32::from(rgb[0]) * 77 + i32::from(rgb[1]) * 150 + i32::from(rgb[2]) * 29 + 128)
        >> 8) as f32;
    let sat_f = ambiance.palette_saturation;
    [0, 1, 2].map(|c| {
        let sat = (luma + sat_f * (f32::from(rgb[c]) - luma))
            .round()
            .clamp(0.0, 255.0);
        (sat * ambiance.ground_tint[c]).round().clamp(0.0, 255.0) as u8
    })
}

/// Builds an owned graded copy of `pal` for indexed terrain tiles (never mutating `inputs.palettes`).
pub(crate) fn grade_tile_palette(pal: &Palette, ambiance: &BiomeAmbiance) -> Palette {
    let colors = pal.colors.map(|c| {
        let [r, g, b] = apply_ambiance_to_rgb([c.r, c.g, c.b], ambiance);
        Rgb8 { r, g, b }
    });
    Palette { colors }
}

/// Effective tint multiplier `[r, g, b]` in floating-point (`0.0..=1.992`).
#[inline]
pub(crate) fn effective_tile_tint_f32(table_tint: [i32; 3], ambiance: &BiomeAmbiance) -> [f32; 3] {
    [0, 1, 2]
        .map(|c| ((table_tint[c] as f32 / 1000.0) * ambiance.ambient_tint[c]).clamp(0.0, 1.992))
}

/// Scales cell brightness `b` by `ambiance.ambient_level` before `Shade::new`.
#[inline]
pub(crate) fn biome_brightness(brightness: i32, ambiance: &BiomeAmbiance) -> i32 {
    ((brightness as f32) * ambiance.ambient_level)
        .round()
        .clamp(0.0, 4000.0) as i32
}

/// Builds a `Shade` for a custom RGBA terrain tile carrying `TerrainGrade`,
/// `[lr, lg, lb]` (`128 = 1.0×`), and `emissive` (`0..=31`).
pub(crate) fn custom_tile_shade(
    base: usize,
    rows: usize,
    brightness: i32,
    table_tint: [i32; 3],
    ambiance: &BiomeAmbiance,
    emissive: f32,
) -> Shade {
    let eff = effective_tile_tint_f32(table_tint, ambiance);
    let lr = [0, 1, 2].map(|c| (eff[c] * 128.0).round().clamp(0.0, 255.0) as u8);
    let em = (emissive * 31.0).round().clamp(0.0, 31.0) as u8;
    let b = biome_brightness(brightness, ambiance);
    Shade::new(base, rows, b).with_tint(StatusTint {
        rgb: lr,
        mode: TintMode::TerrainGrade,
        intensity: em,
    })
}

/// Builds a `Shade` for an indexed fallback terrain tile under a custom biome so it
/// participates in the unified `light_alpha`-driven `biome_fog` pass identically.
pub(crate) fn indexed_tile_shade(
    base: usize,
    rows: usize,
    brightness: i32,
    ambiance: &BiomeAmbiance,
) -> Shade {
    let b = biome_brightness(brightness, ambiance);
    Shade::new(base, rows, b).with_tint(StatusTint {
        rgb: [128, 128, 128],
        mode: TintMode::TerrainGrade,
        intensity: 0,
    })
}

/// Encodes `Scene::biome_fog` (`[fr, fg, fb, fog_s]` with `fog_s in 0..=204`).
#[inline]
pub(crate) fn biome_fog_uniform(ambiance: &BiomeAmbiance) -> [u8; 4] {
    let fog_s = (ambiance.fog_strength * 255.0).round().clamp(0.0, 204.0) as u8;
    [
        ambiance.fog_color[0],
        ambiance.fog_color[1],
        ambiance.fog_color[2],
        fog_s,
    ]
}

/// Remap classified ground before picker sampling and ambiance grading. Installed
/// RGB previews have no reliable terrain classification and skip this step.
pub(crate) fn remap_generated_preview(
    rgb: &mut [u8],
    roles: &glasnost_mapgen::PreviewRoles,
    biome: &Biome,
) {
    use glasnost_mapgen::PreviewRole;
    let colors = &biome.ambiance.minimap_colors;
    if colors.is_empty() {
        return;
    }
    roles.remap(rgb, |role| {
        let role = match role {
            PreviewRole::Clear => TerrainRole::Clear,
            PreviewRole::Water => TerrainRole::Water,
            PreviewRole::Road => TerrainRole::Road,
            PreviewRole::Rough => TerrainRole::Rough,
            PreviewRole::Green => TerrainRole::Green,
            PreviewRole::Sand => TerrainRole::Sand,
            PreviewRole::Ramp => TerrainRole::Ramp,
        };
        colors.get(&role).copied()
    });
}

/// Applies the active biome's ambiance transform to a map preview RGBA buffer in place
/// (for `client_maps.rs` `PREVIEW_IMAGE` decoding, leaving `.map` bytes & `map_id` untouched).
pub(crate) fn preview_rgba_with_biome(rgba: &mut [u8], width: u32, height: u32, biome: &Biome) {
    let expected = (width as usize)
        .saturating_mul(height as usize)
        .saturating_mul(4);
    let len = rgba.len().min(expected);
    let amb = &biome.ambiance;
    let tint = [0, 1, 2].map(|c| (amb.ambient_tint[c] * amb.ambient_level).clamp(0.0, 2.0));
    for px in rgba[..len].as_chunks_mut::<4>().0 {
        if px[3] == 0 {
            continue;
        }
        let graded = apply_ambiance_to_rgb([px[0], px[1], px[2]], amb);
        for c in 0..3 {
            px[c] = ((f32::from(graded[c])) * tint[c]).round().clamp(0.0, 255.0) as u8;
        }
    }
}

/// Deterministic variant hash for `"sheet"` terrain layers.
#[inline]
pub(crate) fn mix_hash(x: i32, y: i32, sub_tile: u8) -> u32 {
    let mut h = (x as u32).wrapping_mul(0x9E37_79B9)
        ^ (y as u32).wrapping_mul(0x85EB_CA6B)
        ^ u32::from(sub_tile).wrapping_mul(0xC2B2_AE35);
    h ^= h >> 16;
    h = h.wrapping_mul(0x7FEB_352D);
    h ^= h >> 15;
    h = h.wrapping_mul(0x846C_A68B);
    h ^ (h >> 16)
}

/// Computes seamless phase `(phase_u, phase_v)` and sheet `variant` for a layer at cell `c`.
pub(crate) fn layer_coords(layer: &TerrainLayer, c: CellXY, sub_tile: u8) -> (u16, u16, u8) {
    match layer.mode {
        TerrainMode::Seamless { tile_cells } => {
            let tc = i32::from(tile_cells.max(1));
            let (u, v0) = cell_top(c.x, c.y);
            let wx0 = u - DIAMOND_WIDTH / 2;
            let wy0 = v0;
            let pw = 60 * tc;
            let ph = 30 * tc;
            (wx0.rem_euclid(pw) as u16, wy0.rem_euclid(ph) as u16, 0)
        }
        TerrainMode::Sheet { columns, rows } => {
            let count = (columns * rows).max(1);
            (0, 0, (mix_hash(c.x, c.y, sub_tile) % count) as u8)
        }
    }
}

/// Samples one RGBA texel from `layer` at physical diamond coordinate `(tx, ty)`
/// at density `density`, applying static `palette_saturation` + `ground_tint`.
#[allow(clippy::too_many_arguments)]
fn sample_terrain_layer(
    layer: &TerrainLayer,
    phase_u: u16,
    phase_v: u16,
    variant: u8,
    tx: i32,
    ty: i32,
    density: u8,
    ambiance: &BiomeAmbiance,
) -> [u8; 4] {
    let s = i32::from(density.max(1));
    let (src_w, src_h) = layer.image.dimensions();
    if src_w == 0 || src_h == 0 {
        return [0, 0, 0, 255];
    }
    let (sx, sy) = match layer.mode {
        TerrainMode::Seamless { tile_cells } => {
            let tc = i32::from(tile_cells.max(1));
            let w_period = 60 * tc * s;
            let h_period = 30 * tc * s;
            let u_phys = (i32::from(phase_u) * s + tx).rem_euclid(w_period);
            let v_phys = (i32::from(phase_v) * s + ty).rem_euclid(h_period);
            let sx = ((u_phys as i64 * i64::from(src_w)) / i64::from(w_period))
                .clamp(0, i64::from(src_w - 1)) as u32;
            let sy = ((v_phys as i64 * i64::from(src_h)) / i64::from(h_period))
                .clamp(0, i64::from(src_h - 1)) as u32;
            (sx, sy)
        }
        TerrainMode::Sheet { columns, rows } => {
            let cols = columns.max(1);
            let rows = rows.max(1);
            let cw = (src_w / cols).max(1);
            let ch = (src_h / rows).max(1);
            let cell = u32::from(variant) % (cols * rows);
            let ox = (cell % cols) * cw;
            let oy = (cell / cols) * ch;
            let w_box = 60 * s;
            let h_box = 30 * s;
            let lx = tx.rem_euclid(w_box);
            let ly = ty.rem_euclid(h_box);
            let sx =
                ox + ((lx as u64 * u64::from(cw)) / (w_box as u64)).min(u64::from(cw - 1)) as u32;
            let sy =
                oy + ((ly as u64 * u64::from(ch)) / (h_box as u64)).min(u64::from(ch - 1)) as u32;
            (sx.min(src_w - 1), sy.min(src_h - 1))
        }
    };
    let p = layer.image.get_pixel(sx, sy).0;
    let graded = apply_ambiance_to_rgb([p[0], p[1], p[2]], ambiance);
    [graded[0], graded[1], graded[2], p[3]]
}

/// Computes minimum normalized distance `[0..1]` from logical pixel `(lx, ly)` to any
/// wet cardinal diamond edge indicated by 4-bit `water_mask` (`N=1, E=2, S=4, W=8`).
fn shore_edge_distance(lx: i32, ly: i32, water_mask: u8) -> f32 {
    // Diamond vertices in logical 60×30 coordinates:
    // Top = (30, 0), Right = (59, 14), Bottom = (30, 28), Left = (0, 14)
    // Cardinal neighbors in isometric cell coordinates:
    // N = (cx, cy - 1) -> NE edge (Top -> Right): u_ne = (30 - (lx - 30) / 2 - ly) / 28?
    // Using exact barycentric coordinates of the isometric diamond:
    // a = (lx - 30) / 30 in [-1, 1], b = (ly - 14) / 14 in [-1, 1]:
    // Edges:
    //   NW (W = cx - 1, cy): a + b = -1 -> dist = (1 + a + b) / 2
    //   NE (N = cx, cy - 1): -a + b = -1 -> dist = (1 - a + b) / 2
    //   SE (E = cx + 1, cy): a + b = +1 -> dist = (1 - a - b) / 2
    //   SW (S = cx, cy + 1): -a + b = +1 -> dist = (1 + a - b) / 2
    let a = (lx as f32 - 29.5) / 29.5;
    let b = (ly as f32 - 14.0) / 14.5;
    let mut min_d = 1.0f32;
    if water_mask & 1 != 0 {
        // N: (cx, cy - 1) -> NE edge
        min_d = min_d.min(((1.0 - a + b) * 0.5).clamp(0.0, 1.0));
    }
    if water_mask & 2 != 0 {
        // E: (cx + 1, cy) -> SE edge
        min_d = min_d.min(((1.0 - a - b) * 0.5).clamp(0.0, 1.0));
    }
    if water_mask & 4 != 0 {
        // S: (cx, cy + 1) -> SW edge
        min_d = min_d.min(((1.0 + a - b) * 0.5).clamp(0.0, 1.0));
    }
    if water_mask & 8 != 0 {
        // W: (cx - 1, cy) -> NW edge
        min_d = min_d.min(((1.0 + a + b) * 0.5).clamp(0.0, 1.0));
    }
    min_d
}

/// Cache key for a synthesized custom surface diamond tile.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct SurfaceTileKey {
    pub primary_role: TerrainRole,
    pub phase_u: u16,
    pub phase_v: u16,
    pub variant: u8,
    pub sec_role: Option<TerrainRole>,
    pub sec_phase_u: u16,
    pub sec_phase_v: u16,
    pub sec_variant: u8,
    pub slope: u8,
    pub water_mask: u8,
    pub density: u8,
}

/// Cache key for Case A custom cliff extra (reusing stock TMP extra silhouette & depth).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CliffExtraColorKey {
    pub role: TerrainRole,
    pub phase_u: u16,
    pub phase_v: u16,
    pub variant: u8,
    pub stock_extra_id: u32,
    pub density: u8,
}

/// Cache key for Case B synthetic extruded cliff drop (`se_drop` / `sw_drop` in `0..=14`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct CliffFaceKey {
    pub role: TerrainRole,
    pub phase_u: u16,
    pub phase_v: u16,
    pub variant: u8,
    pub se_drop: u8,
    pub sw_drop: u8,
    pub density: u8,
}

/// Cache key for custom terrain props.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub(crate) struct PropCacheKey {
    pub image_ptr: usize,
    pub crop: [u32; 4],
    pub logical_size: (i32, i32),
    pub scale: u8,
    pub density: u8,
}

/// CPU-bounded cache of synthesized custom terrain diamonds, cliff faces,
/// props, plus permanently pinned emergency `1×` diamond & all 21 slope F3 depth planes.
pub(crate) struct TilesetCache {
    emergency_diamond_id: Option<u32>,
    slope_depth_ids: [Option<u32>; SLOPE_COUNT],
    surface_tiles: BTreeMap<SurfaceTileKey, u32>,
    cliff_extras: BTreeMap<CliffExtraColorKey, u32>,
    synthetic_cliffs: BTreeMap<CliffFaceKey, (u32, u32)>,
    props: BTreeMap<PropCacheKey, u32>,
    slot_bytes: BTreeMap<u32, usize>,
    cpu_bytes: usize,
    cpu_cap: usize,
    capacity_miss: bool,
    #[cfg(test)]
    peak_bytes: usize,
    free_rgba: Vec<u32>,
    free_indexed: Vec<u32>,
}

impl Default for TilesetCache {
    fn default() -> Self {
        Self::with_cap(DEFAULT_TILESET_CPU_CAP)
    }
}

impl TilesetCache {
    pub(crate) fn with_cap(cpu_cap: usize) -> Self {
        Self {
            emergency_diamond_id: None,
            slope_depth_ids: [None; SLOPE_COUNT],
            surface_tiles: BTreeMap::new(),
            cliff_extras: BTreeMap::new(),
            synthetic_cliffs: BTreeMap::new(),
            props: BTreeMap::new(),
            slot_bytes: BTreeMap::new(),
            cpu_bytes: 0,
            cpu_cap,
            capacity_miss: false,
            #[cfg(test)]
            peak_bytes: 0,
            free_rgba: Vec::new(),
            free_indexed: Vec::new(),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn cpu_bytes(&self) -> usize {
        self.cpu_bytes
    }

    /// Check the full scratch and resident cost before synthesizing any pixels.
    fn fits(&mut self, need: usize) -> bool {
        if need > self.cpu_cap.saturating_sub(self.cpu_bytes) {
            self.capacity_miss = true;
            return false;
        }
        #[cfg(test)]
        {
            self.peak_bytes = self.peak_bytes.max(self.cpu_bytes + need);
        }
        true
    }

    #[cfg(test)]
    pub(super) fn cap_at_residency(&mut self) -> usize {
        self.cpu_cap = self.cpu_bytes;
        self.peak_bytes = self.cpu_bytes;
        self.cpu_cap
    }

    #[cfg(test)]
    pub(super) fn peak_bytes(&self) -> usize {
        self.peak_bytes
    }

    /// Eagerly pre-reserves ONE shared emergency `1×` diamond (`9,000` B) AND
    /// ALL 21 logical `60×30` slope F3 depth planes (`37,800` B) before any
    /// optional terrain synthesis runs (Section 4.3, J14, K05, N06).
    pub(crate) fn ensure_pinned_fallbacks(&mut self, scene: &mut Scene, biome: &Biome) {
        if self.emergency_diamond_id.is_none() {
            let mut rgba = vec![0u8; (DIAMOND_BOX_W * DIAMOND_BOX_H * 4) as usize];
            let source_layer = biome
                .terrain
                .clear()
                .or_else(|| biome.terrain.first_layer());
            let fallback_rgb = biome
                .ambiance
                .minimap_colors
                .get(&TerrainRole::Clear)
                .copied()
                .map(|rgb| apply_ambiance_to_rgb(rgb, &biome.ambiance))
                .unwrap_or_else(|| apply_ambiance_to_rgb([110, 125, 95], &biome.ambiance));
            for ty in 0..DIAMOND_BOX_H as i32 {
                for tx in 0..DIAMOND_BOX_W as i32 {
                    if !compose::in_diamond(tx, ty) {
                        continue;
                    }
                    let c = match source_layer {
                        Some(layer) => {
                            sample_terrain_layer(layer, 0, 0, 0, tx, ty, 1, &biome.ambiance)
                        }
                        None => [fallback_rgb[0], fallback_rgb[1], fallback_rgb[2], 255],
                    };
                    let idx = ((ty as u32 * DIAMOND_BOX_W + tx as u32) * 4) as usize;
                    rgba[idx] = c[0];
                    rgba[idx + 1] = c[1];
                    rgba[idx + 2] = c[2];
                    rgba[idx + 3] = 255;
                }
            }
            if let Some(id) =
                scene.put_rgba_scaled_owned(None, DIAMOND_BOX_W, DIAMOND_BOX_H, 1, rgba, None)
            {
                self.emergency_diamond_id = Some(id);
                self.cpu_bytes = self.cpu_bytes.saturating_add(EMERGENCY_DIAMOND_BYTES);
            }
        }
        for slope in 0..SLOPE_COUNT {
            if self.slope_depth_ids[slope].is_none() {
                let depth_img = synthesize_slope_depth_plane(slope as u8);
                let id = scene.add_image(depth_img);
                self.slope_depth_ids[slope] = Some(id);
                self.cpu_bytes = self
                    .cpu_bytes
                    .saturating_add((DIAMOND_BOX_W * DIAMOND_BOX_H) as usize);
            }
        }
    }

    /// Returns the permanently pinned shared emergency `1×` diamond image ID.
    #[inline]
    pub(crate) fn emergency_diamond_id(&self) -> Option<u32> {
        self.emergency_diamond_id
    }

    /// Returns the permanently pinned logical `60×30` slope F3 depth image ID for `slope`.
    #[inline]
    pub(crate) fn slope_depth_id(&self, slope: u8) -> Option<u32> {
        let s = if usize::from(slope) < SLOPE_COUNT {
            usize::from(slope)
        } else {
            0
        };
        self.slope_depth_ids[s]
    }

    /// Fallible surface diamond synthesis, stepping down density from `key.density`
    /// to `1` under CPU cap pressure.
    pub(crate) fn try_get_surface_tile(
        &mut self,
        scene: &mut Scene,
        biome: &Biome,
        mut key: SurfaceTileKey,
    ) -> Option<u32> {
        let primary = biome.terrain.get(key.primary_role)?;
        let max_d = key.density.min(primary.scale).max(1);
        for d in (1..=max_d).rev() {
            key.density = d;
            if let Some(&id) = self.surface_tiles.get(&key) {
                return Some(id);
            }
            let s = u32::from(d);
            let w = DIAMOND_BOX_W * s;
            let h = DIAMOND_BOX_H * s;
            let need = (w as usize).checked_mul(h as usize)?.checked_mul(5)?;
            if !self.fits(need) {
                continue;
            }
            let sec_layer = key.sec_role.and_then(|r| biome.terrain.get(r));
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            for ty in 0..h as i32 {
                let ly = ty / (s as i32);
                for tx in 0..w as i32 {
                    let lx = tx / (s as i32);
                    if !compose::in_diamond(lx, ly) {
                        continue;
                    }
                    let mut c = sample_terrain_layer(
                        primary,
                        key.phase_u,
                        key.phase_v,
                        key.variant,
                        tx,
                        ty,
                        d,
                        &biome.ambiance,
                    );
                    if let Some(sec) = sec_layer
                        && key.water_mask != 0
                        && primary.shore_blend > 0.0
                    {
                        let dist = shore_edge_distance(lx, ly, key.water_mask);
                        let weight = (1.0 - dist / primary.shore_blend.max(1e-3)).clamp(0.0, 1.0);
                        if weight > 0.0 {
                            let sc = sample_terrain_layer(
                                sec,
                                key.sec_phase_u,
                                key.sec_phase_v,
                                key.sec_variant,
                                tx,
                                ty,
                                d,
                                &biome.ambiance,
                            );
                            for ch in 0..3 {
                                let blended =
                                    f32::from(c[ch]) * (1.0 - weight) + f32::from(sc[ch]) * weight;
                                c[ch] = blended.round().clamp(0.0, 255.0) as u8;
                            }
                        }
                    }
                    let idx = ((ty as u32 * w + tx as u32) * 4) as usize;
                    rgba[idx] = c[0];
                    rgba[idx + 1] = c[1];
                    rgba[idx + 2] = c[2];
                    rgba[idx + 3] = 255;
                }
            }
            let reuse = self.free_rgba.pop();
            if let Some(id) = scene.put_rgba_scaled_owned(reuse, w, h, d, rgba, None) {
                self.cpu_bytes = self.cpu_bytes.saturating_add(need);
                self.slot_bytes.insert(id, need);
                self.surface_tiles.insert(key, id);
                return Some(id);
            }
            if let Some(r) = reuse {
                self.free_rgba.push(r);
            }
        }
        None
    }

    /// Case A custom cliff extra: paints custom texture inside the verbatim `1×`
    /// stock TMP extra silhouette mask (`logical_mask` of size `lw × lh`), stepping
    /// down density under CPU cap.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn try_get_cliff_extra(
        &mut self,
        scene: &mut Scene,
        biome: &Biome,
        mut key: CliffExtraColorKey,
        logical_mask: &[u8],
        lw: u32,
        lh: u32,
    ) -> Option<u32> {
        let layer = biome.terrain.get(key.role)?;
        if lw == 0 || lh == 0 || logical_mask.len() != (lw as usize) * (lh as usize) {
            return None;
        }
        let max_d = key.density.min(layer.scale).max(1);
        for d in (1..=max_d).rev() {
            key.density = d;
            if let Some(&id) = self.cliff_extras.get(&key) {
                return Some(id);
            }
            let s = u32::from(d);
            let w = lw.checked_mul(s)?;
            let h = lh.checked_mul(s)?;
            let need = (w as usize).checked_mul(h as usize)?.checked_mul(5)?;
            if !self.fits(need) {
                continue;
            }
            let shade = layer.face_shade.clamp(0.2, 1.0);
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            for ty in 0..h {
                let ly = ty / s;
                for tx in 0..w {
                    let lx = tx / s;
                    if logical_mask[(ly * lw + lx) as usize] == 0 {
                        continue;
                    }
                    let c = sample_terrain_layer(
                        layer,
                        key.phase_u,
                        key.phase_v,
                        key.variant,
                        tx as i32,
                        ty as i32,
                        d,
                        &biome.ambiance,
                    );
                    let idx = ((ty * w + tx) * 4) as usize;
                    rgba[idx] = (f32::from(c[0]) * shade).round().clamp(0.0, 255.0) as u8;
                    rgba[idx + 1] = (f32::from(c[1]) * shade).round().clamp(0.0, 255.0) as u8;
                    rgba[idx + 2] = (f32::from(c[2]) * shade).round().clamp(0.0, 255.0) as u8;
                    rgba[idx + 3] = 255;
                }
            }
            let reuse = self.free_rgba.pop();
            if let Some(id) = scene.put_rgba_scaled_owned(reuse, w, h, d, rgba, None) {
                self.cpu_bytes = self.cpu_bytes.saturating_add(need);
                self.slot_bytes.insert(id, need);
                self.cliff_extras.insert(key, id);
                return Some(id);
            }
            if let Some(r) = reuse {
                self.free_rgba.push(r);
            }
        }
        None
    }

    /// Case B synthetic extruded cliff drop (`se_drop` / `sw_drop` in `0..=14`, at least
    /// one positive): returns `(color_id, depth_id)` where logical depth image has
    /// exact F3 value `e = (30 - y_bot(lx)).clamp(0, 255) as u8` on every covered pixel!
    pub(crate) fn try_get_synthetic_cliff(
        &mut self,
        scene: &mut Scene,
        biome: &Biome,
        mut key: CliffFaceKey,
    ) -> Option<(u32, u32)> {
        let se_drop = key.se_drop.min(14);
        let sw_drop = key.sw_drop.min(14);
        if se_drop == 0 && sw_drop == 0 {
            return None;
        }
        key.se_drop = se_drop;
        key.sw_drop = sw_drop;
        let layer = biome.terrain.get(key.role)?;
        let max_drop = se_drop.max(sw_drop);
        let lh = 15 * u32::from(max_drop) + DIAMOND_BOX_H;
        let lw = DIAMOND_BOX_W;
        let max_d = key.density.min(layer.scale).max(1);

        for d in (1..=max_d).rev() {
            key.density = d;
            if let Some(&pair) = self.synthetic_cliffs.get(&key) {
                return Some(pair);
            }
            let s = u32::from(d);
            let w = lw * s;
            let h = lh * s;
            let color_bytes = (w as usize).checked_mul(h as usize)?.checked_mul(5)?;
            let depth_bytes = (lw as usize).checked_mul(lh as usize)?;
            let need = color_bytes.checked_add(depth_bytes)?;
            if !self.fits(need) {
                continue;
            }
            let shade = layer.face_shade.clamp(0.2, 1.0);
            let mut rgba = vec![0u8; (w * h * 4) as usize];
            let mut depth = vec![0u8; (lw * lh) as usize];

            for lx in 0..lw as i32 {
                let y_bot = if lx < 30 {
                    14 + lx / 2
                } else {
                    28 - (lx - 30) / 2
                };
                let drop = if lx < 30 { sw_drop } else { se_drop };
                if drop == 0 {
                    continue;
                }
                let ext = 15 * i32::from(drop);
                let e = (30 - y_bot).clamp(0, 255) as u8;
                let y_start = (y_bot + 1).max(0);
                let y_end = (y_bot + 1 + ext).min(lh as i32);
                for ly in y_start..y_end {
                    depth[(ly as u32 * lw + lx as u32) as usize] = e;
                    for sub_y in 0..s {
                        let ty = ly as u32 * s + sub_y;
                        for sub_x in 0..s {
                            let tx = lx as u32 * s + sub_x;
                            let c = sample_terrain_layer(
                                layer,
                                key.phase_u,
                                key.phase_v,
                                key.variant,
                                tx as i32,
                                ty as i32,
                                d,
                                &biome.ambiance,
                            );
                            let idx = ((ty * w + tx) * 4) as usize;
                            rgba[idx] = (f32::from(c[0]) * shade).round().clamp(0.0, 255.0) as u8;
                            rgba[idx + 1] =
                                (f32::from(c[1]) * shade).round().clamp(0.0, 255.0) as u8;
                            rgba[idx + 2] =
                                (f32::from(c[2]) * shade).round().clamp(0.0, 255.0) as u8;
                            rgba[idx + 3] = 255;
                        }
                    }
                }
            }
            let reuse_c = self.free_rgba.pop();
            let Some(cid) = scene.put_rgba_scaled_owned(reuse_c, w, h, d, rgba, None) else {
                if let Some(r) = reuse_c {
                    self.free_rgba.push(r);
                }
                continue;
            };
            let depth_img = IndexedImage::new(lw, lh, depth).expect("synthetic cliff depth");
            let did = if let Some(reuse_d) = self.free_indexed.pop() {
                assert!(scene.resize_image(reuse_d, depth_img));
                reuse_d
            } else {
                scene.add_image(depth_img)
            };
            self.cpu_bytes = self.cpu_bytes.saturating_add(need);
            self.slot_bytes.insert(cid, color_bytes);
            self.slot_bytes.insert(did, depth_bytes);
            self.synthetic_cliffs.insert(key, (cid, did));
            return Some((cid, did));
        }
        None
    }

    /// Synthesizes & caches a custom biome terrain prop frame at up to `max_density`.
    pub(crate) fn try_get_prop(
        &mut self,
        scene: &mut Scene,
        prop: &PropSpec,
        frame: u32,
        max_density: u8,
        ambiance: &BiomeAmbiance,
    ) -> Option<u32> {
        let count = (prop.columns * prop.rows).max(1);
        let cell = frame % count;
        let max_d = max_density.min(prop.scale).max(1);
        let ptr = std::sync::Arc::as_ptr(&prop.image) as usize;
        let (pw, ph) = prop.physical_size;
        let ox = (cell % prop.columns) * pw;
        let oy = (cell / prop.columns) * ph;
        for d in (1..=max_d).rev() {
            let key = PropCacheKey {
                image_ptr: ptr,
                crop: [ox, oy, pw, ph],
                logical_size: prop.logical_size,
                scale: prop.scale,
                density: d,
            };
            if let Some(&id) = self.props.get(&key) {
                return Some(id);
            }
            let s = u32::from(d);
            let (lw, lh) = (prop.logical_size.0 as u32, prop.logical_size.1 as u32);
            let (tw, th) = (lw * s, lh * s);
            let need = (tw as usize).checked_mul(th as usize)?.checked_mul(5)?;
            if !self.fits(need) {
                continue;
            }
            let mut rgba = Vec::with_capacity((tw * th * 4) as usize);
            for dy in 0..th {
                let sy = if d == prop.scale {
                    dy
                } else {
                    (((2 * u64::from(dy) + 1) * u64::from(ph)) / (2 * u64::from(th))) as u32
                };
                for dx in 0..tw {
                    let sx = if d == prop.scale {
                        dx
                    } else {
                        (((2 * u64::from(dx) + 1) * u64::from(pw)) / (2 * u64::from(tw))) as u32
                    };
                    let p = prop.image.get_pixel(ox + sx, oy + sy).0;
                    let graded = apply_ambiance_to_rgb([p[0], p[1], p[2]], ambiance);
                    rgba.extend_from_slice(&[graded[0], graded[1], graded[2], p[3]]);
                }
            }
            let reuse = self.free_rgba.pop();
            if let Some(id) = scene.put_rgba_scaled_owned(reuse, tw, th, d, rgba, None) {
                self.cpu_bytes = self.cpu_bytes.saturating_add(need);
                self.slot_bytes.insert(id, need);
                self.props.insert(key, id);
                return Some(id);
            }
            if let Some(r) = reuse {
                self.free_rgba.push(r);
            }
        }
        None
    }

    /// Snapshots and removes optional tileset/prop cache entries prohibited by `tier`
    /// (`> 1×` at `Tier1+`, ALL optional custom terrain/props at `Tier3`), ALWAYS
    /// preserving the permanently pinned emergency `1×` diamond and all 21 slope F3 depths!
    /// Returns `(rgba_ids_to_free, indexed_ids_to_free)` so the caller can release them
    /// AFTER rebuilding retained map art (O05, R06).
    pub(crate) fn take_evicted_slots_for_tier(
        &mut self,
        tier: GpuDegradeTier,
    ) -> (Vec<u32>, Vec<u32>) {
        // Only capacity misses during the upcoming rebuild can require a retry.
        self.capacity_miss = false;
        let mut rgba_ids = Vec::new();
        let mut idx_ids = Vec::new();
        let drop_all_optional = tier >= GpuDegradeTier::Tier3;
        let max_d = tier.max_scale();

        self.surface_tiles.retain(|k, &mut id| {
            if drop_all_optional || k.density > max_d {
                rgba_ids.push(id);
                false
            } else {
                true
            }
        });
        self.cliff_extras.retain(|k, &mut id| {
            if drop_all_optional || k.density > max_d {
                rgba_ids.push(id);
                false
            } else {
                true
            }
        });
        self.synthetic_cliffs.retain(|k, &mut (cid, did)| {
            if drop_all_optional || k.density > max_d {
                rgba_ids.push(cid);
                idx_ids.push(did);
                false
            } else {
                true
            }
        });
        self.props.retain(|k, &mut id| {
            if drop_all_optional || k.density > max_d {
                rgba_ids.push(id);
                false
            } else {
                true
            }
        });
        (rgba_ids, idx_ids)
    }

    /// Releases previously evicted tileset slots AFTER retained map art has been rebuilt.
    /// Returns whether any synthesis was blocked while these slots were still charged.
    pub(crate) fn release_evicted_slots(
        &mut self,
        scene: &mut Scene,
        rgba_ids: &[u32],
        idx_ids: &[u32],
    ) -> bool {
        for &id in rgba_ids {
            let freed = scene.clear_image_slot_preserving_rgba_tag(id);
            let charged = self.slot_bytes.remove(&id).unwrap_or(freed);
            self.cpu_bytes = self.cpu_bytes.saturating_sub(charged);
            if !self.free_rgba.contains(&id) {
                self.free_rgba.push(id);
            }
        }
        for &id in idx_ids {
            let charged = self.slot_bytes.remove(&id).unwrap_or_else(|| {
                scene
                    .images
                    .get(id as usize)
                    .map_or(0, |i| i.pixels().len())
            });
            let _ = scene.resize_image(id, IndexedImage::empty());
            self.cpu_bytes = self.cpu_bytes.saturating_sub(charged);
            if !self.free_indexed.contains(&id) {
                self.free_indexed.push(id);
            }
        }
        std::mem::take(&mut self.capacity_miss)
    }

    /// Convenience immediate eviction helper for tests / standalone use (preserves
    /// all 21 slope depths and the shared emergency `1×` diamond!).
    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn evict_for_tier(&mut self, scene: &mut Scene, tier: GpuDegradeTier) {
        let (rgba_ids, idx_ids) = self.take_evicted_slots_for_tier(tier);
        self.release_evicted_slots(scene, &rgba_ids, &idx_ids);
    }
}

/// Computes the 4-bit cardinal `water_mask` (`N=1, E=2, S=4, W=8`) for cell `c`.
pub(crate) fn cardinal_water_mask(cat: &Catalogue, grid: &glasnost_map::CellGrid, c: CellXY) -> u8 {
    let is_water = |nc: CellXY| {
        grid.get(nc).is_some_and(|cell| {
            cell.land == land::WATER
                || in_role_set(cat, cell.tile, cat.roles.water)
                || cat
                    .roles
                    .waterfalls
                    .iter()
                    .any(|&wf| in_role_set(cat, cell.tile, wf))
        })
    };
    let mut mask = 0u8;
    if is_water(CellXY::new(c.x, c.y - 1)) {
        mask |= 1;
    }
    if is_water(CellXY::new(c.x + 1, c.y)) {
        mask |= 2;
    }
    if is_water(CellXY::new(c.x, c.y + 1)) {
        mask |= 4;
    }
    if is_water(CellXY::new(c.x - 1, c.y)) {
        mask |= 8;
    }
    mask
}

/// Computes positive front cliff drops `(se_drop, sw_drop)` in `0..=14` for cell `c`
/// using widened `i32` subtraction (Section 4.3).
pub(crate) fn front_cliff_drops(grid: &glasnost_map::CellGrid, c: CellXY, level: i8) -> (u8, u8) {
    let own = i32::from(level);
    let drop_to = |nc: CellXY| -> u8 {
        grid.get(nc)
            .map_or(0, |n| (own - i32::from(n.level)).clamp(0, 14) as u8)
    };
    // SE neighbor = (x + 1, y), SW neighbor = (x, y + 1) in isometric coordinates.
    (
        drop_to(CellXY::new(c.x + 1, c.y)),
        drop_to(CellXY::new(c.x, c.y + 1)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_render::compose::{DEPTH_REFERENCE, QUANTUM};

    fn screen_row_depth(r_screen: i32, origin_row: i32) -> i32 {
        (DEPTH_REFERENCE - (r_screen + origin_row)).rem_euclid(65536)
    }

    fn quantize_upright(d: i32) -> i32 {
        // F2 upright quantum Q(x) = x - (x mod 3) matching compose.rs
        d - d.rem_euclid(QUANTUM)
    }

    fn tile_depth(v0: i32, origin_row: i32, e: u8) -> i32 {
        (screen_row_depth(v0 - origin_row + 30, origin_row) + i32::from(e)).rem_euclid(65536)
    }

    fn upright_body_depth(world_r1: i32, world_r: i32, origin_row: i32, z: i32, f: i32) -> i32 {
        let r1 = world_r1 - origin_row;
        let r = world_r - origin_row;
        let base = screen_row_depth(r1, origin_row) - height_lift(z) - 1 + f;
        quantize_upright(base) - (r1 - r).div_euclid(QUANTUM)
    }

    /// Verifies ALL 21 slopes across all 256×256 subcell positions (both horizontal
    /// rounding brackets = 2,752,512 projections), panned origin parity (`origin_row = 60`),
    /// flat `F = 20`, rear occlusion table, and level-14 synthetic cliff per-row inequality!
    #[test]
    fn exact_f3_depth_all_21_slopes_panned_origin_and_rear_table() {
        let planes: Vec<IndexedImage> = (0..SLOPE_COUNT as u8)
            .map(synthesize_slope_depth_plane)
            .collect();

        // 1. Panned-origin parity (O08): origin_row = 0 vs origin_row = 60.
        let flat_e_center = planes[0].pixels()[(15 * DIAMOND_BOX_W + 30) as usize];
        assert_eq!(flat_e_center, 15);
        for origin_row in [0, 60] {
            let td = tile_depth(300, origin_row, flat_e_center);
            let bd = upright_body_depth(285, 285, origin_row, 208, 0);
            assert_eq!(td, 32453, "origin_row={origin_row}");
            assert_eq!(bd, 32451, "origin_row={origin_row}");
            assert!(
                bd < td,
                "standing flat level-2 visible at origin_row={origin_row}"
            );
        }

        // 2. Own-diamond-covered same-cell F=0 invariant across ALL 21 slopes & 256^2 subcells!
        let mut covered = 0usize;
        for slope in 0..SLOPE_COUNT as u8 {
            let plane = &planes[usize::from(slope)];
            for ry in 0..=255i32 {
                for rx in 0..=255i32 {
                    let z = glasnost_sim::surface::surface_height(0, slope, rx, ry, false);
                    let lift = height_lift(z);
                    let unlifted_off = (15 * (rx + ry)) / 256;
                    let ly = unlifted_off - lift;
                    let dx = 30 * (rx - ry);
                    let lx_floor = 30 + dx.div_euclid(256);
                    let lx_ceil = 30 - (-dx).div_euclid(256);
                    for lx in [lx_floor, lx_ceil] {
                        if compose::in_diamond(lx, ly) {
                            covered += 1;
                            let e =
                                plane.pixels()[(ly as u32 * DIAMOND_BOX_W + lx as u32) as usize];
                            let td = tile_depth(300, 0, e);
                            let world_r1 = 300 + unlifted_off - lift;
                            let bd = upright_body_depth(world_r1, world_r1, 0, z, 0);
                            assert!(
                                bd < td,
                                "slope {slope} ({rx},{ry}) -> ({lx},{ly}): bd={bd} >= td={td} (e={e})"
                            );
                        }
                    }
                }
            }
        }
        assert_eq!(covered, 1_546_462);

        // 3. Steep slope 13 pixel (30, 0): e = 30, tile_depth = 32468, rear occlusion table.
        let e13 = planes[13].pixels()[30];
        assert_eq!(e13, 30);
        let td13 = tile_depth(300, 0, e13);
        assert_eq!(td13, 32468);
        // Same-cell level 2 standing feet (F=0):
        assert_eq!(upright_body_depth(270, 270, 0, 208, 0), 32466);
        assert_eq!(upright_body_depth(285, 285, 0, 208, 0), 32451);
        assert_eq!(upright_body_depth(300, 300, 0, 208, 0), 32436);
        // Same-cell flat level-0 center with nonzero cliff bias F=20 fails strict <:
        assert_eq!(upright_body_depth(315, 315, 0, 0, 20), 32472);
        assert!(upright_body_depth(315, 315, 0, 0, 20) >= tile_depth(300, 0, 15));
        // Rear front-corner (248, 248) exact table:
        assert_eq!(upright_body_depth(299, 270, 0, 0, 0), 32457); // visible
        assert_eq!(upright_body_depth(284, 270, 0, 104, 0), 32462); // visible
        assert_eq!(upright_body_depth(299, 240, 0, 0, 10), 32459); // visible (rise 4, F=10)
        assert_eq!(upright_body_depth(299, 240, 0, 0, 20), 32468); // occluded by equality (rise 4, F=20)
        assert_eq!(upright_body_depth(299, 225, 0, 0, 20), 32463); // visible (rise 5, F=20)

        // 4. Slope 17 pixel (30, 0) exact depth e = 22 (32460 at C=32768, v0=300, N06).
        let e17 = planes[17].pixels()[30];
        assert_eq!(e17, 22);
        assert_eq!(tile_depth(300, 0, e17), 32460);

        // 5. Level-14 synthetic cliff at lx=30 (y_bot=28, e=2 -> tile_depth=32440) vs rear level-0 F=20:
        let y_bot_30 = 28i32;
        let e_cliff = (30 - y_bot_30) as u8;
        assert_eq!(e_cliff, 2);
        let td_cliff = tile_depth(300, 0, e_cliff);
        assert_eq!(td_cliff, 32440);
        // 180 rows above foot r1=299 -> r=119: body_depth = 32427 < 32440 (visible!)
        assert_eq!(upright_body_depth(299, 119, 0, 0, 20), 32427);
        assert!(upright_body_depth(299, 119, 0, 0, 20) < td_cliff);
    }

    #[test]
    fn shared_prop_sheet_respects_each_grid_and_density_in_both_orders() {
        let image = std::sync::Arc::new(image::RgbaImage::from_fn(64, 32, |x, _| {
            image::Rgba(if x < 32 {
                [235, 0, 0, 255]
            } else {
                [0, 0, 170, 255]
            })
        }));
        let prop = |columns| PropSpec {
            image: image.clone(),
            columns,
            rows: 1,
            scale: 2,
            physical_size: (64 / columns, 32),
            logical_size: (32 / columns as i32, 16),
            offset: [0; 2],
            shadow: false,
        };
        let ambiance = BiomeAmbiance::default();
        for order in [[1, 2], [2, 1]] {
            let mut cache = TilesetCache::default();
            let mut scene = Scene::default();
            for density in [2, 1] {
                if density == 1 {
                    cache.evict_for_tier(&mut scene, GpuDegradeTier::Tier1);
                }
                for columns in order {
                    for frame in 0..columns {
                        let id = cache
                            .try_get_prop(&mut scene, &prop(columns), frame, density, &ambiance)
                            .unwrap();
                        let w = 32 / columns * u32::from(density);
                        assert_eq!(scene.logical_size(id), (32 / columns, 16));
                        assert_eq!(scene.image_scale(id), density);
                        assert_eq!(scene.images[id as usize].width(), w);
                        for (i, p) in scene.rgb_indices(id).unwrap().iter().enumerate() {
                            let blue = frame == 1 || (columns == 1 && (i as u32 % w) >= w / 2);
                            assert_eq!(*p, if blue { [0, 0, 170, 0] } else { [235, 0, 0, 0] });
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn pinned_fallbacks_survive_tier3_eviction_with_all_21_slopes() {
        let mut scene = Scene::default();
        let biome = Biome {
            id: glasnost_mapgen::BiomeSlug::parse("test-biome").unwrap(),
            name: "Test".into(),
            base_theater: None,
            auto_apply_theaters: Vec::new(),
            terrain: Default::default(),
            props: Default::default(),
            ambiance: BiomeAmbiance::default(),
            provider: crate::game::mod_package::ProviderId::Loose,
        };
        let mut cache = TilesetCache::with_cap(64 * 1024);
        cache.ensure_pinned_fallbacks(&mut scene, &biome);
        assert!(cache.emergency_diamond_id().is_some());
        for s in 0..SLOPE_COUNT as u8 {
            assert!(cache.slope_depth_id(s).is_some(), "slope {s}");
        }
        assert_eq!(
            cache.cpu_bytes(),
            EMERGENCY_DIAMOND_BYTES + ALL_SLOPE_DEPTH_BYTES
        );

        // Tier 3 eviction MUST preserve emergency diamond and all 21 slope depths!
        cache.evict_for_tier(&mut scene, GpuDegradeTier::Tier3);
        assert!(cache.emergency_diamond_id().is_some());
        for s in 0..SLOPE_COUNT as u8 {
            let did = cache.slope_depth_id(s).unwrap();
            assert_eq!(scene.images[did as usize].width(), DIAMOND_BOX_W);
            assert_eq!(scene.images[did as usize].height(), DIAMOND_BOX_H);
        }
    }
}
