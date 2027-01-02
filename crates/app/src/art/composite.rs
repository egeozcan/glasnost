//! Mixed sprite vehicles follow the same single-rectangle rule as
//! indexed bodies, turrets and barrels (S-0105 claim 12). Compose before
//! the depth test, cloak and light pass so all three are applied once.

use std::collections::{BTreeMap, BTreeSet};

use glasnost_render::{
    compose::{Shade, expand565},
    scene::Scene,
};
use image::{Rgba, RgbaImage};

use super::Sheet;

type Part = (u32, [i32; 2]);
type Key = (usize, u64, Vec<(u32, u64, [i32; 2])>, u8);

const MAX_COMPOSITE_PIXELS: usize = 16 * 1024 * 1024;
const LEGACY_COMPOSITE_PIXELS: usize = 4 * 1024 * 1024;

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Composite {
    Draw(Part),
    Culled,
    Fallback,
}

pub(crate) struct Composites {
    // A partially covered palette pixel may contribute to literal RGB.
    // Include the owner's neutral palette row, revision, part image
    // generations, and output density in the key.
    cache: BTreeMap<Key, (Part, u64)>,
    free: Vec<u32>,
    pixels: usize,
    tier_max_density: u8,
    warned: BTreeSet<usize>,
    /// One representative fallback for the current drawing's notes.
    pub(crate) warning: Option<String>,
}

impl Default for Composites {
    fn default() -> Self {
        Self {
            cache: BTreeMap::new(),
            free: Vec::new(),
            pixels: 0,
            tier_max_density: 4,
            warned: BTreeSet::new(),
            warning: None,
        }
    }
}

impl Composites {
    fn fallback(&mut self, sheet: &Sheet, reason: &str) -> Composite {
        if self.warned.insert(sheet.id) {
            let warning = match &sheet.layer {
                Some(name) => format!(
                    "{name}: glasnost-art entry {} could not combine turret sprites ({reason}), keeping original art",
                    sheet.entry
                ),
                None => format!(
                    "glasnost-art entry {} could not combine turret sprites ({reason}), keeping original art",
                    sheet.entry
                ),
            };
            log::warn!("{warning}");
            self.warning.get_or_insert(warning);
        }
        Composite::Fallback
    }

    #[cfg(test)]
    pub(crate) fn get(
        &mut self,
        scene: &mut Scene,
        parts: &[Part],
        row: Shade,
        now: u64,
        sheet: &Sheet,
        visible: bool,
    ) -> Composite {
        self.get_with_tier(
            scene,
            parts,
            row,
            now,
            sheet,
            visible,
            self.tier_max_density,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub(crate) fn get_with_tier(
        &mut self,
        scene: &mut Scene,
        parts: &[Part],
        row: Shade,
        now: u64,
        sheet: &Sheet,
        visible: bool,
        tier_max_density: u8,
    ) -> Composite {
        use Composite::{Culled, Draw, Fallback};
        if let [part] = parts {
            return if visible { Draw(*part) } else { Culled };
        }
        let rect = |&(id, [x, y]): &Part| {
            let (lw, lh) = scene.logical_size(id);
            (x, y, x + lw as i32, y + lh as i32)
        };
        let Some((l, t, r, b)) = parts
            .iter()
            .map(rect)
            .reduce(|a, c| (a.0.min(c.0), a.1.min(c.1), a.2.max(c.2), a.3.max(c.3)))
        else {
            return Fallback;
        };
        let (lw, lh) = ((r - l) as u32, (b - t) as u32);
        let cap = tier_max_density.min(self.tier_max_density).clamp(1, 4);
        let max_scale = parts
            .iter()
            .map(|&(id, _)| scene.image_scale(id))
            .max()
            .unwrap_or(1)
            .min(cap)
            .clamp(1, 4);
        let pixel_budget = if max_scale > 1 || scene.has_scaled_images() {
            MAX_COMPOSITE_PIXELS
        } else {
            LEGACY_COMPOSITE_PIXELS
        };
        // Highest output density affordable for a new composite allocation.
        let affordable = (self.cache.len() < 4096 && lw <= 512 && lh <= 512)
            .then(|| {
                (1..=max_scale).rev().find(|&s| {
                    let (pw, ph) = (lw * u32::from(s), lh * u32::from(s));
                    pw <= 2048
                        && ph <= 2048
                        && self.pixels + (pw as usize) * (ph as usize) <= pixel_budget
                })
            })
            .flatten();
        let neutral = Shade::new(row.base as usize, usize::from(row.rows), 1000).row(127);
        let revision = scene
            .rows_rewritten
            .get(&(neutral as u32))
            .copied()
            .unwrap_or_default();
        let key_parts: Vec<(u32, u64, [i32; 2])> = parts
            .iter()
            .map(|&(id, off)| (id, scene.image_generation(id), off))
            .collect();
        // Reuse the highest already-cached scale that is at least as sharp as
        // anything we could newly afford (or any cached scale when full).
        let mut lookup = (neutral, revision, key_parts, 0);
        for s in (1..=max_scale).rev() {
            if affordable.is_some_and(|a| s < a) {
                break;
            }
            lookup.3 = s;
            if let Some((part, used)) = self.cache.get_mut(&lookup) {
                if !visible {
                    return Culled;
                }
                *used = now;
                return Draw(*part);
            }
        }
        let out_scale = affordable.unwrap_or(1);
        let (w, h) = (lw * u32::from(out_scale), lh * u32::from(out_scale));
        let limit = if lw > 512 || lh > 512 {
            Some("combined dimensions exceed 512 pixels")
        } else if self.cache.len() >= 4096 {
            Some("4096 cached combinations")
        } else if affordable.is_none() || self.pixels + (w as usize) * (h as usize) > pixel_budget {
            Some("combined pixel budget exhausted")
        } else {
            None
        };
        if let Some(reason) = limit {
            return self.fallback(sheet, reason);
        }
        // Check the limits before culling. An oversized composition can
        // fall back to an original body that extends into the view.
        if !visible {
            return Culled;
        }
        let Some(palette) = scene.rows.get(neutral) else {
            return self.fallback(sheet, "missing palette row");
        };
        let mut pixels = RgbaImage::new(w, h);
        let mut indices = vec![0; (w * h) as usize];
        let out_s = u32::from(out_scale);
        for &(id, [x, y]) in parts {
            let frame = &scene.images[id as usize];
            let colours = scene.rgb_indices(id);
            let src_s = u32::from(scene.image_scale(id));
            let (fw, fh) = (frame.width(), frame.height());
            let (plw, plh) = (fw / src_s, fh / src_s);
            let (dst_w, dst_h) = (plw * out_s, plh * out_s);
            let ox = (x - l) as u32 * out_s;
            let oy = (y - t) as u32 * out_s;
            let cov_pixels = frame.pixels();
            for dy in 0..dst_h {
                let sy = if src_s == out_s {
                    dy
                } else {
                    (((2 * u64::from(dy) + 1) * u64::from(fh)) / (2 * u64::from(dst_h))) as u32
                };
                let src_row = (sy * fw) as usize;
                let py = oy + dy;
                for dx in 0..dst_w {
                    let sx = if src_s == out_s {
                        dx
                    } else {
                        (((2 * u64::from(dx) + 1) * u64::from(fw)) / (2 * u64::from(dst_w))) as u32
                    };
                    let i = src_row + sx as usize;
                    let coverage = cov_pixels[i];
                    if coverage == 0 {
                        continue;
                    }
                    let px = ox + dx;
                    let dst = pixels.get_pixel_mut(px, py);
                    let out = &mut indices[(py * w + px) as usize];
                    let (index, mut src) = match colours {
                        Some(pixels) => {
                            let [r, g, b, index] = pixels[i];
                            (index, Rgba([r, g, b, coverage]))
                        }
                        None => (coverage, Rgba([0, 0, 0, 255])),
                    };
                    if index != 0 {
                        let (r, g, b) = expand565(palette[usize::from(index)]);
                        src = Rgba([r, g, b, src[3]]);
                    }
                    // Preserve palette lookups wherever a pixel still has a
                    // single index. A mix of different colours uses literal RGB.
                    if src[3] == 255 || dst[3] == 0 {
                        *out = index;
                        *dst = src;
                    } else {
                        // Straight-alpha source over. Round only once, keeping
                        // an opaque body opaque for every turret alpha.
                        let a = u32::from(src[3]);
                        let front = a * 255;
                        let back = u32::from(dst[3]) * (255 - a);
                        let total = front + back;
                        for c in 0..3 {
                            let weighted = u32::from(src[c]) * front + u32::from(dst[c]) * back;
                            dst[c] = ((weighted + total / 2) / total) as u8;
                        }
                        dst[3] = ((total + 127) / 255) as u8;
                        if *out != index {
                            *out = 0;
                        }
                    }
                }
            }
        }
        let reuse = self.free.last().copied();
        let Some(id) =
            scene.put_rgba_scaled(reuse, w, h, out_scale, pixels.into_raw(), Some(&indices))
        else {
            return self.fallback(sheet, "could not store the image");
        };
        if reuse.is_some() {
            self.free.pop();
        }
        let part = (id, [l, t]);
        lookup.3 = out_scale;
        self.cache.insert(lookup, (part, now));
        self.pixels += (w * h) as usize;
        Draw(part)
    }

    /// Immediately evicts HD composites (`out_scale > max_scale`) and any
    /// composites referencing rewritten source frames on a GPU tier transition,
    /// releasing BOTH RGBA and indexed companion images while preserving exact
    /// `self.pixels` and `self.free`.
    pub(crate) fn evict_for_tier(&mut self, scene: &mut Scene, max_scale: u8) -> usize {
        let cap = max_scale.clamp(1, 4);
        self.tier_max_density = cap;
        let mut evicted = 0usize;
        self.cache.retain(|key, &mut ((id, _), _)| {
            let out_scale = key.3;
            let source_stale = key
                .2
                .iter()
                .any(|&(part_id, part_gen, _)| scene.image_generation(part_id) != part_gen);
            if out_scale <= cap && !source_stale {
                return true;
            }
            self.pixels = self
                .pixels
                .saturating_sub(scene.images[id as usize].pixels().len());
            scene
                .put_rgba_scaled(Some(id), 0, 0, 1, Vec::new(), None)
                .expect("a composite pair");
            self.free.push(id);
            evicted += 1;
            false
        });
        evicted
    }

    /// Retire poses with the other transient images (including any barrel
    /// they reference), keeping RGBA pairs available for the next redraw.
    pub(crate) fn retire(&mut self, scene: &mut Scene, stale: impl Fn(u64) -> bool) {
        self.cache.retain(|_, &mut ((id, _), used)| {
            if !stale(used) {
                return true;
            }
            self.pixels -= scene.images[id as usize].pixels().len();
            scene
                .put_rgba_scaled(Some(id), 0, 0, 1, Vec::new(), None)
                .expect("a composite pair");
            self.free.push(id);
            false
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use glasnost_fmt::image::IndexedImage;

    #[test]
    fn oversized_combination_reports_its_entry_once() {
        let mut scene = Scene::default();
        let id = scene.add_rgba(1, 1, vec![255; 4], None).unwrap();
        let parts = [(id, [0, 0]), (id, [512, 0])];
        let mut cache = Composites::default();
        let row = Shade::new(0, 1, 1000);
        let single = Sheet::for_test(2, None, 3);
        for frame in 0..2 {
            assert_eq!(
                cache.get(&mut scene, &parts, row, frame, &single, true),
                Composite::Fallback
            );
            assert_eq!(
                cache
                    .warning
                    .take()
                    .is_some_and(|s| s.starts_with("glasnost-art entry 3") && s.contains("512")),
                frame == 0
            );
        }
        // Layered sheet uses its layer prefix and local 1-based entry while deduplicating by sheet.id.
        let layered_a = Sheet::for_test(5, Some("LayerA"), 1);
        let layered_b = Sheet::for_test(6, Some("LayerB"), 1);
        assert_eq!(
            cache.get(&mut scene, &parts, row, 2, &layered_a, true),
            Composite::Fallback
        );
        let warn_a = cache.warning.take().expect("LayerA warning");
        assert!(
            warn_a.starts_with("LayerA: glasnost-art entry 1 could not combine turret sprites"),
            "{warn_a}"
        );
        assert_eq!(
            cache.get(&mut scene, &parts, row, 3, &layered_a, true),
            Composite::Fallback
        );
        assert!(cache.warning.is_none());
        // Distinct sheet.id with the same local entry 1 emits its own warning once.
        assert_eq!(
            cache.get(&mut scene, &parts, row, 4, &layered_b, true),
            Composite::Fallback
        );
        let warn_b = cache.warning.take().expect("LayerB warning");
        assert!(
            warn_b.starts_with("LayerB: glasnost-art entry 1 could not combine turret sprites"),
            "{warn_b}"
        );
    }

    /// spec: S-0104 claim 15. Even palette entry 1 must take the same
    /// shade row when the other part of the vehicle is custom art.
    #[test]
    fn indexed_turret_retains_its_first_palette_colour_in_dim_light() {
        use glasnost_render::{
            compose::{ComposeQuirks, DEPTH_REFERENCE, DepthTest, Paint, Profile},
            scene::{Filter, Group, Item, ItemDepth, View},
        };
        let mut scene = Scene::default();
        let shade = Shade::new(0, 53, 1000);
        for i in 0..53 {
            let mut row = [0; 256];
            row[1] = if i == shade.row(127) {
                31 << 11
            } else {
                15 << 11
            };
            scene.add_row(row);
        }
        let body = scene
            .add_rgba(2, 1, [0, 255, 0, 255].repeat(2), None)
            .unwrap();
        let turret = scene.add_image(IndexedImage::new(1, 1, vec![1]).unwrap());
        let parts = [(body, [0, 0]), (turret, [0, 0])];
        let sheet = Sheet::for_test(0, None, 1);
        let Composite::Draw((mixed, _)) =
            Composites::default().get(&mut scene, &parts, shade, 0, &sheet, true)
        else {
            panic!("expected a visible composite");
        };
        for (x, image) in [(0, turret), (1, mixed)] {
            scene.items.push(Item {
                image,
                x,
                y: 0,
                test: DepthTest::Reader,
                depth: ItemDepth::Profile {
                    profile: Profile::Upright,
                    bias: 0,
                    companion: None,
                },
                paint: Paint::Lit(shade),
                group: Group::Vehicles,
                provisional: false,
                object: None,
                stack: None,
            });
        }
        let view = View {
            origin: (0, 0),
            size: (3, 1),
            reference: DEPTH_REFERENCE,
        };
        let frame = scene.compose_lit(
            &view,
            &Filter::default(),
            &ComposeQuirks::default(),
            Some(vec![64; 3]),
        );
        assert_eq!(frame.color[0], 15 << 11);
        assert_eq!(frame.color[1], frame.color[0]);
        assert_eq!(frame.color[2], 32 << 5);
    }

    #[test]
    fn translucent_turret_blends_over_the_owners_colours_before_cloaking() {
        let mut scene = Scene::default();
        let base = scene.add_row([0xf800; 256]);
        let body = scene.add_image(IndexedImage::new(1, 2, vec![23; 2]).unwrap());
        let turret = scene
            .add_rgba(2, 1, [0, 0, 255, 128].repeat(2), None)
            .unwrap();
        let parts = [(body, [0, -1]), (turret, [-1, -1])];
        let row = Shade::new(base, 1, 1000);
        let sheet = Sheet::for_test(0, None, 1);
        let mut cache = Composites::default();
        let Composite::Draw(part) = cache.get(&mut scene, &parts, row, 0, &sheet, true) else {
            panic!("expected a visible composite");
        };
        assert_eq!(part.1, [-1, -1]);
        assert_eq!(scene.images[part.0 as usize].pixels(), &[128, 255, 0, 255]);
        let colours = scene.rgb_indices(part.0).unwrap();
        assert_eq!(colours[0], [0, 0, 255, 0]);
        assert_eq!(colours[1], [127, 0, 128, 0]);
        assert_eq!(colours[3][3], 23);
        assert_eq!(
            cache.get(&mut scene, &parts, row, 1, &sheet, true),
            Composite::Draw(part)
        );
        assert_eq!(
            cache.get(&mut scene, &parts, row, 2, &sheet, false),
            Composite::Culled
        );
        assert!(scene.replace_rows(base, &[[0x07e0; 256]]));
        let Composite::Draw(updated) = cache.get(&mut scene, &parts, row, 2, &sheet, true) else {
            panic!("expected a relit composite");
        };
        assert_eq!(scene.rgb_indices(updated.0).unwrap()[1], [0, 127, 128, 0]);
        cache.retire(&mut scene, |last| last < 2);
        assert!(scene.rgb_indices(part.0).unwrap().is_empty());
        assert_eq!(scene.rgb_indices(updated.0).unwrap().len(), 4);
        assert_eq!(cache.pixels, 4);
    }

    #[test]
    fn scaled_mixed_vehicle_composite_resamples_and_invalidates_by_generation() {
        let mut scene = Scene::default();
        let base = scene.add_row([0x07e0; 256]);
        // 2x RGBA body (4x4 physical -> 2x2 logical) + 1x indexed turret (2x2 logical).
        let body = scene
            .add_rgba_scaled(4, 4, 2, [200, 50, 10, 255].repeat(16), None)
            .unwrap();
        let turret = scene.add_image(IndexedImage::new(2, 2, vec![5; 4]).unwrap());
        let row = Shade::new(base, 1, 1000);
        let sheet = Sheet::for_test(0, None, 1);
        let mut cache = Composites::default();
        let parts = [(body, [0, 0]), (turret, [1, 0])];
        let Composite::Draw((mixed, offset)) = cache.get(&mut scene, &parts, row, 0, &sheet, true)
        else {
            panic!("expected a 2x composite");
        };
        assert_eq!(offset, [0, 0]);
        assert_eq!(scene.image_scale(mixed), 2);
        assert_eq!(scene.logical_size(mixed), (3, 2));
        assert_eq!(scene.images[mixed as usize].width(), 6);
        assert_eq!(scene.images[mixed as usize].height(), 4);

        // Non-integral 2x + 3x mix resamples cleanly to 3x output scale.
        let turret3 = scene
            .add_rgba_scaled(3, 3, 3, [10, 20, 240, 255].repeat(9), None)
            .unwrap();
        let parts23 = [(body, [0, 0]), (turret3, [0, 0])];
        let Composite::Draw((mixed3, _)) = cache.get(&mut scene, &parts23, row, 1, &sheet, true)
        else {
            panic!("expected a 3x non-integral composite");
        };
        assert_eq!(scene.image_scale(mixed3), 3);
        assert_eq!(scene.logical_size(mixed3), (2, 2));
        assert_eq!(scene.images[mixed3 as usize].width(), 6);
        assert_eq!(scene.images[mixed3 as usize].height(), 6);

        // Mutating the source body bumps its generation and invalidates the composite cache.
        scene
            .put_rgba_scaled(Some(body), 4, 4, 2, [10, 220, 30, 255].repeat(16), None)
            .unwrap();
        let Composite::Draw((mixed_after, _)) = cache.get(&mut scene, &parts, row, 2, &sheet, true)
        else {
            panic!("expected recomposed 2x image after generation bump");
        };
        assert_ne!(mixed_after, mixed);
        assert_eq!(scene.rgb_indices(mixed_after).unwrap()[0], [10, 220, 30, 0]);
    }

    #[test]
    fn cached_hd_composite_hits_when_budget_is_full_or_stepped_down() {
        let mut scene = Scene::default();
        let base = scene.add_row([0x07e0; 256]);
        let body = scene
            .add_rgba_scaled(4, 4, 2, [200, 50, 10, 255].repeat(16), None)
            .unwrap();
        let turret = scene.add_image(IndexedImage::new(2, 2, vec![5; 4]).unwrap());
        let row = Shade::new(base, 1, 1000);
        let sheet = Sheet::for_test(0, None, 1);
        let parts = [(body, [0, 0]), (turret, [0, 0])];
        let mut cache = Composites::default();

        let Composite::Draw(first) = cache.get(&mut scene, &parts, row, 0, &sheet, true) else {
            panic!("expected initial 2x composite");
        };
        assert_eq!(scene.image_scale(first.0), 2);
        assert_eq!(cache.cache.len(), 1);

        // At full budget, probing must reuse the cached 2x entry without falling back or duplicating.
        cache.pixels = MAX_COMPOSITE_PIXELS;
        assert_eq!(
            cache.get(&mut scene, &parts, row, 5, &sheet, true),
            Composite::Draw(first)
        );
        assert_eq!(cache.cache.len(), 1);
        assert_eq!(cache.cache.values().next().unwrap().1, 5);
        assert!(cache.warning.is_none());

        // With room only for 1x (4 px) and not 2x (16 px), probing must still hit the cached 2x entry.
        cache.pixels = MAX_COMPOSITE_PIXELS - 4;
        assert_eq!(
            cache.get(&mut scene, &parts, row, 9, &sheet, true),
            Composite::Draw(first)
        );
        assert_eq!(cache.cache.len(), 1);
        assert_eq!(cache.cache.values().next().unwrap().1, 9);
    }

    #[test]
    fn one_x_composite_succeeds_in_mixed_hd_scene_past_legacy_cap() {
        let mut scene = Scene::default();
        let base = scene.add_row([0x07e0; 256]);
        let row = Shade::new(base, 1, 1000);
        let sheet = Sheet::for_test(0, None, 1);
        let body1 = scene
            .add_rgba(2, 2, [100, 120, 140, 255].repeat(4), None)
            .unwrap();
        let turret1 = scene.add_image(IndexedImage::new(2, 2, vec![5; 4]).unwrap());
        let parts1 = [(body1, [0, 0]), (turret1, [0, 0])];

        // Pure 1x scene still enforces the exact 4M legacy cap.
        let mut legacy_cache = Composites {
            pixels: LEGACY_COMPOSITE_PIXELS,
            ..Default::default()
        };
        assert_eq!(
            legacy_cache.get(&mut scene, &parts1, row, 0, &sheet, true),
            Composite::Fallback
        );

        // Adding any scaled image switches the scene to the 16M mixed HD composite budget,
        // so 1x vehicles do not starve once 2x composites push usage past 4M.
        let _hd = scene
            .add_rgba_scaled(4, 4, 2, [200, 50, 10, 255].repeat(16), None)
            .unwrap();
        let mut mixed_cache = Composites {
            pixels: LEGACY_COMPOSITE_PIXELS + 1024,
            ..Default::default()
        };
        let Composite::Draw((mixed, _)) =
            mixed_cache.get(&mut scene, &parts1, row, 1, &sheet, true)
        else {
            panic!("expected 1x composite to succeed under 16M mixed HD budget");
        };
        assert_eq!(scene.image_scale(mixed), 1);
    }

    #[test]
    fn evict_for_tier_releases_hd_composites_immediately_and_caps_future_scale() {
        let mut scene = Scene::default();
        let base = scene.add_row([0x07e0; 256]);
        let row = Shade::new(base, 1, 1000);
        let sheet = Sheet::for_test(0, None, 1);
        let body2 = scene
            .add_rgba_scaled(4, 4, 2, [200, 50, 10, 255].repeat(16), None)
            .unwrap();
        let turret1 = scene.add_image(IndexedImage::new(2, 2, vec![5; 4]).unwrap());
        let body1 = scene
            .add_rgba(2, 2, [10, 20, 30, 255].repeat(4), None)
            .unwrap();

        let mut cache = Composites::default();
        let Composite::Draw((hd_id, _)) = cache.get(
            &mut scene,
            &[(body2, [0, 0]), (turret1, [0, 0])],
            row,
            0,
            &sheet,
            true,
        ) else {
            panic!("expected 2x composite");
        };
        let Composite::Draw((base_id, _)) = cache.get(
            &mut scene,
            &[(body1, [0, 0]), (turret1, [0, 0])],
            row,
            0,
            &sheet,
            true,
        ) else {
            panic!("expected 1x composite");
        };
        assert_eq!(scene.image_scale(hd_id), 2);
        assert_eq!(scene.image_scale(base_id), 1);
        assert_eq!(cache.pixels, 16 + 4);

        let evicted = cache.evict_for_tier(&mut scene, 1);
        assert_eq!(evicted, 1);
        assert_eq!(cache.pixels, 4);
        assert_eq!(cache.free, vec![hd_id]);
        assert_eq!(scene.images[hd_id as usize].width(), 0);
        assert!(scene.rgb_indices(hd_id).unwrap().is_empty());
        assert_eq!(scene.images[base_id as usize].width(), 2);

        // Subsequent request with 2x body input must stay capped at 1x and reuse freed slot.
        let Composite::Draw((capped_id, _)) = cache.get(
            &mut scene,
            &[(body2, [0, 0]), (turret1, [0, 0])],
            row,
            1,
            &sheet,
            true,
        ) else {
            panic!("expected 1x capped composite");
        };
        assert_eq!(capped_id, hd_id);
        assert_eq!(scene.image_scale(capped_id), 1);
        assert_eq!(cache.pixels, 8);
    }
}
