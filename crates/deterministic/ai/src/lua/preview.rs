//! Public map facts. Never ask the live grid, placement, pathfinder or
//! spawn assignment for a better estimate than the map picker shows.

use glasnost_map::{CellXY, Footprint, Header, Map, Preview, Theater};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Summary {
    pub width: i32,
    pub height: i32,
    pub theater: Theater,
    pub water: Option<i32>,
    pub starts: Vec<(i32, CellXY)>,
}

impl Summary {
    // Validate the bounded inputs of a restored VM before using them.
    // spec: S-0009 claim 25 (numbered markers)
    pub fn valid(&self, f: &Footprint, theater: Theater) -> bool {
        self.width == f.width
            && self.height == f.height
            && self.theater == theater
            && self
                .water
                .map_or(self.starts.is_empty(), |n| (0..=100).contains(&n))
            && self.starts.len() <= 8
            && self
                .starts
                .iter()
                .all(|(n, c)| (1..=8).contains(n) && f.is_legal(*c))
    }

    pub fn new(map: &Map) -> Self {
        let water = map.preview.as_ref().and_then(water_percent);
        Self {
            width: map.footprint.width,
            height: map.footprint.height,
            theater: map.theater,
            water,
            starts: if water.is_some() {
                markers(map, &map.header)
            } else {
                Vec::new()
            },
        }
    }
}

fn water_percent(p: &Preview) -> Option<i32> {
    let n = u64::from(p.width) * u64::from(p.height);
    // spec: S-0009 claim 24 (packed RGB). A missing stream with dimensions
    // decodes to black in a loaded map, but the picker has no image.
    if n == 0 || n.checked_mul(3)? != p.rgb.len() as u64 {
        return None;
    }
    let (width, height, samples) = p.picker_pixels();
    let shown = u64::from(width) * u64::from(height);
    let mut blank = true;
    let mut water = 0;
    // nocite: design: own AI, count blue-dominant pixels, discount pale snow and purple deposits
    for rgb in samples {
        blank &= rgb == [0, 0, 0];
        let [r, g, b] = rgb.map(i32::from);
        water += u64::from(b - r >= 24 && b - g >= 10 && g >= r);
    }
    (!blank).then_some(((water * 100 + shown / 2) / shown) as i32) // nocite: round to the nearest percent
}

// spec: S-0009 claim 25 and Formulas. Compute the same per-mille
// displacement as the picker (including wrapping arithmetic).
const SCALE: i32 = 1000; // spec: S-0009 Constants (marker scale)

fn axis(value: i32, origin: i32, extent: i32, size: i32) -> Option<i32> {
    let m = value
        .wrapping_sub(origin)
        .wrapping_mul(SCALE)
        .wrapping_div(extent);
    if !(0..=SCALE).contains(&m) {
        return None;
    }
    // nocite: design: own AI, round the shown position to the closest map cell
    let scaled = (i64::from(m) * i64::from(size) + i64::from(SCALE / 2)) / i64::from(SCALE);
    i32::try_from(scaled).ok()
}

fn markers(map: &Map, h: &Header) -> Vec<(i32, CellXY)> {
    // spec: S-0009 claim 25 and Edge cases (no markers for zero extent)
    if !(1..=8).contains(&h.count) || h.extent.0 == 0 || h.extent.1 == 0 {
        return Vec::new();
    }
    let f = map.footprint;
    h.pairs
        .iter()
        .take(h.count as usize)
        .enumerate()
        .filter_map(|(i, pair)| {
            let [x, y] = (*pair)?;
            let u = axis(x?, h.origin.0, h.extent.0, f.width)?;
            let v = axis(y?, h.origin.1, h.extent.1, f.height)?;
            // Invert the isometric projection used to draw a map thumbnail.
            let mut c = CellXY::new(u.checked_add(v)?, f.width.checked_sub(u)?.checked_add(v)?);
            // Both axes were rounded down. The other parity, one cell
            // east, projects to the same marker and can be the only legal
            // inverse at the top or left edge of the diamond.
            if !f.is_legal(c) {
                c.x = c.x.checked_add(1)?;
            }
            f.is_legal(c).then_some((i as i32 + 1, c))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fixture;

    #[test]
    fn oversized_thumbnails_only_count_pixels_the_picker_uploads() {
        let mut p = Preview {
            width: 2048,
            height: 2,
            rgb: [45, 122, 80].repeat(4096),
        };
        assert_eq!(water_percent(&p), Some(0));
        for (i, px) in p.rgb.as_chunks_mut::<3>().0.iter_mut().enumerate() {
            if i >= 2048 || i % 2 == 1 {
                px.copy_from_slice(&[0, 60, 120]);
            }
        }
        assert_eq!(water_percent(&p), Some(0));
        for px in p.rgb[..2048 * 3]
            .as_chunks_mut::<3>()
            .0
            .iter_mut()
            .step_by(2)
        {
            px.fill(0);
        }
        assert_eq!(water_percent(&p), None);
    }

    // spec: S-0009 claims 24–25 (thumbnail and numbered markers).
    #[test]
    fn both_parities_at_the_map_edges_keep_their_markers() {
        let mut map = fixture::map();
        map.footprint.width = 70;
        map.footprint.height = 43;
        // The free-pack projection rounds both axes down. The missing
        // parity bit may shift x by one cell, but must never lose a start.
        let project = |c: CellXY| [(c.x - c.y + 70) / 2, (c.x + c.y - 70) / 2];
        for x in 0..=113 {
            for y in 0..=113 {
                let c = CellXY::new(x, y);
                if !map.footprint.is_legal(c) {
                    continue;
                }
                let point = project(c);
                let header = Header {
                    count: 1,
                    origin: (0, 0),
                    extent: (70, 43),
                    pairs: vec![Some(point.map(Some))],
                };
                let shown = markers(&map, &header);
                assert_eq!(shown.len(), 1, "{c:?} projected to {point:?}");
                assert_eq!(project(shown[0].1), point);
                assert!(map.footprint.is_legal(shown[0].1));
            }
        }
    }

    // spec: S-0009 claims 24–25 (thumbnail and numbered markers).
    #[test]
    fn estimate_from_picker_only() {
        let mut map = fixture::map();
        // Non-square, including a start near the top edge. The forward
        // projection is the one the free pack writes into the header.
        map.footprint.width = 70;
        map.footprint.height = 43;
        let points = [CellXY::new(12, 60), CellXY::new(80, 46)];
        map.header = Header {
            count: 2,
            origin: (5, 6),
            extent: (70, 43),
            pairs: points
                .iter()
                .map(|p| {
                    Some([
                        Some(5 + (p.x - p.y + 70) / 2),
                        Some(6 + (p.x + p.y - 70) / 2),
                    ])
                })
                .collect(),
        };
        map.preview = Some(Preview {
            width: 3,
            height: 1,
            rgb: vec![30, 70, 123, 80, 150, 100, 221, 224, 240],
        });
        let s = Summary::new(&map);
        assert_eq!(s.water, Some(33));
        assert_eq!(s.starts, [(1, points[0]), (2, points[1])]);
        map.header.pairs[0] = Some([Some(i32::MIN), None]);
        assert_eq!(Summary::new(&map).starts, [(2, points[1])]);
        map.header.extent.0 = 0;
        assert!(Summary::new(&map).starts.is_empty());
        map.header.extent.0 = 70;
        map.header.count = 9;
        assert!(Summary::new(&map).starts.is_empty());
        map.header.count = 2;
        for p in [
            None,
            Some(Preview {
                width: 1,
                height: 1,
                rgb: vec![0; 3],
            }),
            Some(Preview {
                width: u32::MAX,
                height: u32::MAX,
                rgb: vec![1],
            }),
        ] {
            map.preview = p;
            let s = Summary::new(&map);
            assert!(s.starts.is_empty());
            assert_eq!(s.water, None);
        }
    }
}
