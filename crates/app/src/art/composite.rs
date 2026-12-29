//! Mixed sprite vehicles follow the same single-rectangle rule as
//! indexed bodies, turrets and barrels (S-0105 claim 12). Compose before
//! the depth test, cloak and light pass so all three are applied once.

use std::collections::{BTreeMap, BTreeSet};

use glasnost_render::{
    compose::{Shade, expand565},
    scene::Scene,
};
use image::{Rgba, RgbaImage};

type Part = (u32, [i32; 2]);
type Key = (usize, u64, Vec<Part>);

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Composite {
    Draw(Part),
    Culled,
    Fallback,
}

#[derive(Default)]
pub(crate) struct Composites {
    // A partially covered palette pixel may contribute to literal RGB.
    // Include the owner's neutral palette row in the key.
    cache: BTreeMap<Key, (Part, u64)>,
    free: Vec<u32>,
    pixels: usize,
    warned: BTreeSet<usize>,
    /// One representative fallback for the current drawing's notes.
    pub(crate) warning: Option<String>,
}

impl Composites {
    fn fallback(&mut self, entry: usize, reason: &str) -> Composite {
        if self.warned.insert(entry) {
            let warning = format!(
                "glasnost-art entry {} could not combine turret sprites ({reason}), keeping original art",
                entry + 1
            );
            log::warn!("{warning}");
            self.warning.get_or_insert(warning);
        }
        Composite::Fallback
    }

    pub(crate) fn get(
        &mut self,
        scene: &mut Scene,
        parts: &[Part],
        row: Shade,
        now: u64,
        entry: usize,
        visible: bool,
    ) -> Composite {
        use Composite::{Culled, Draw, Fallback};
        if let [part] = parts {
            return if visible { Draw(*part) } else { Culled };
        }
        let neutral = Shade::new(row.base as usize, usize::from(row.rows), 1000).row(127);
        let revision = scene
            .rows_rewritten
            .get(&(neutral as u32))
            .copied()
            .unwrap_or_default();
        let key = (neutral, revision, parts.to_vec());
        if let Some((part, used)) = self.cache.get_mut(&key) {
            if !visible {
                return Culled;
            }
            *used = now;
            return Draw(*part);
        }
        let rect = |&(id, [x, y]): &Part| {
            let img = &scene.images[id as usize];
            (x, y, x + img.width() as i32, y + img.height() as i32)
        };
        let Some((l, t, r, b)) = parts
            .iter()
            .map(rect)
            .reduce(|a, c| (a.0.min(c.0), a.1.min(c.1), a.2.max(c.2), a.3.max(c.3)))
        else {
            return Fallback;
        };
        let (w, h) = ((r - l) as u32, (b - t) as u32);
        let limit = if w > 512 || h > 512 {
            Some("combined dimensions exceed 512 pixels")
        } else if self.cache.len() >= 4096 {
            Some("4096 cached combinations")
        } else if self.pixels + (w * h) as usize > 4 * 1024 * 1024 {
            Some("combined pixel budget exhausted")
        } else {
            None
        };
        if let Some(reason) = limit {
            return self.fallback(entry, reason);
        }
        // Check the limits before culling. An oversized composition can
        // fall back to an original body that extends into the view.
        if !visible {
            return Culled;
        }
        let Some(palette) = scene.rows.get(neutral) else {
            return self.fallback(entry, "missing palette row");
        };
        let mut pixels = RgbaImage::new(w, h);
        let mut indices = vec![0; (w * h) as usize];
        for &(id, [x, y]) in parts {
            let frame = &scene.images[id as usize];
            let colours = scene.rgb_indices(id);
            for (i, &coverage) in frame.pixels().iter().enumerate() {
                if coverage == 0 {
                    continue;
                }
                let sx = i as u32 % frame.width() + (x - l) as u32;
                let sy = i as u32 / frame.width() + (y - t) as u32;
                let dst = pixels.get_pixel_mut(sx, sy);
                let out = &mut indices[(sy * w + sx) as usize];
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
        let Some(id) = scene.put_rgba(self.free.pop(), w, h, pixels.into_raw(), Some(&indices))
        else {
            return self.fallback(entry, "could not store the image");
        };
        let part = (id, [l, t]);
        self.cache.insert(key, (part, now));
        self.pixels += (w * h) as usize;
        Draw(part)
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
                .put_rgba(Some(id), 0, 0, Vec::new(), None)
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
        for frame in 0..2 {
            assert_eq!(
                cache.get(&mut scene, &parts, row, frame, 2, true),
                Composite::Fallback
            );
            assert_eq!(
                cache
                    .warning
                    .take()
                    .is_some_and(|s| s.contains("entry 3") && s.contains("512")),
                frame == 0
            );
        }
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
        let Composite::Draw((mixed, _)) =
            Composites::default().get(&mut scene, &parts, shade, 0, 0, true)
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
        let mut cache = Composites::default();
        let Composite::Draw(part) = cache.get(&mut scene, &parts, row, 0, 0, true) else {
            panic!("expected a visible composite");
        };
        assert_eq!(part.1, [-1, -1]);
        assert_eq!(scene.images[part.0 as usize].pixels(), &[128, 255, 0, 255]);
        let colours = scene.rgb_indices(part.0).unwrap();
        assert_eq!(colours[0], [0, 0, 255, 0]);
        assert_eq!(colours[1], [127, 0, 128, 0]);
        assert_eq!(colours[3][3], 23);
        assert_eq!(
            cache.get(&mut scene, &parts, row, 1, 0, true),
            Composite::Draw(part)
        );
        assert_eq!(
            cache.get(&mut scene, &parts, row, 2, 0, false),
            Composite::Culled
        );
        assert!(scene.replace_rows(base, &[[0x07e0; 256]]));
        let Composite::Draw(updated) = cache.get(&mut scene, &parts, row, 2, 0, true) else {
            panic!("expected a relit composite");
        };
        assert_eq!(scene.rgb_indices(updated.0).unwrap()[1], [0, 127, 128, 0]);
        cache.retire(&mut scene, |last| last < 2);
        assert!(scene.rgb_indices(part.0).unwrap().is_empty());
        assert_eq!(scene.rgb_indices(updated.0).unwrap().len(), 4);
        assert_eq!(cache.pixels, 4);
    }
}
