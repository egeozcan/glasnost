//! The battlefields: generated maps, two to eight players, across
//! the six theaters.

mod atlas;

use atlas::{Site::*, chart};
use std::collections::BTreeSet;
use std::fmt::Write as _;

use glasnost_convert::map::synth::{MapText, Record, overlay_stream, record_bytes};

use crate::solid::{noise, smooth};
use crate::terrain::{self, Bank, CORNERS, Ground, Theater};

/// What a map looks like before it is generated.
#[derive(Clone, Copy, Debug)]
pub struct Plan {
    /// Its file name without the extension.
    pub file: &'static str,
    /// Its name.
    pub name: &'static str,
    /// Its theater.
    pub theater: Theater,
    /// Its width and height.
    pub size: (i32, i32),
    design: Design,
}

#[derive(Clone, Copy, Debug)]
enum Design {
    Classic(Classic),
    Atlas(atlas::Chart),
}

#[derive(Clone, Copy, Debug)]
struct Classic {
    /// One start of each group, as parts of the half width and height.
    starts: &'static [(f32, f32)],
    /// Whether the map mirrors left to right as well as turning.
    mirror: bool,
    /// Its water.
    water: Water,
    /// How hilly it is, 0 to 1.
    hills: f32,
    /// How overgrown it is, 0 to 1.
    woods: f32,
    /// How built up it is, 0 to 1.
    town: f32,
}

/// Where a map has water.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Water {
    /// None.
    Dry,
    /// Scattered pools.
    Pools,
    /// A lake in the middle.
    Lake,
    /// A river across, with fords of dry land.
    River,
    /// The sea along two sides.
    Coast,
}

/// The maps.
pub const MAPS: [Plan; 28] = [
    Plan {
        file: "fplock",
        name: "Lockwater",
        theater: Theater::Temperate,
        size: (62, 58),
        design: Design::Classic(Classic {
            starts: &[(-0.58, -0.34)],
            mirror: false,
            water: Water::River,
            hills: 0.5,
            woods: 0.6,
            town: 0.1,
        }),
    },
    Plan {
        file: "fptwin",
        name: "Twin Dunes",
        theater: Theater::Desert,
        size: (58, 58),
        design: Design::Classic(Classic {
            starts: &[(0.05, -0.66)],
            mirror: false,
            water: Water::Pools,
            hills: 0.7,
            woods: 0.35,
            town: 0.1,
        }),
    },
    Plan {
        file: "fpfrost",
        name: "Frostmere",
        theater: Theater::Snow,
        size: (84, 78),
        design: Design::Classic(Classic {
            starts: &[(-0.62, -0.52)],
            mirror: true,
            water: Water::Lake,
            hills: 0.4,
            woods: 0.6,
            town: 0.1,
        }),
    },
    Plan {
        file: "fpparish",
        name: "Parish Ring",
        theater: Theater::Urban,
        size: (80, 76),
        design: Design::Classic(Classic {
            starts: &[(-0.62, -0.52)],
            mirror: true,
            water: Water::Dry,
            hills: 0.3,
            woods: 0.35,
            town: 0.8,
        }),
    },
    Plan {
        file: "fpbasin",
        name: "Quiet Basin",
        theater: Theater::Lunar,
        size: (80, 76),
        design: Design::Classic(Classic {
            starts: &[(-0.60, -0.54)],
            mirror: true,
            water: Water::Pools,
            hills: 0.8,
            woods: 0.3,
            town: 0.0,
        }),
    },
    Plan {
        file: "fpmarket",
        name: "Salt Market",
        theater: Theater::Desert,
        size: (84, 80),
        design: Design::Classic(Classic {
            starts: &[(-0.62, -0.52)],
            mirror: true,
            water: Water::Coast,
            hills: 0.4,
            woods: 0.3,
            town: 0.4,
        }),
    },
    Plan {
        file: "fprow",
        name: "Embassy Row",
        theater: Theater::NewUrban,
        size: (96, 90),
        design: Design::Classic(Classic {
            starts: &[(-0.55, -0.64), (-0.74, 0.0)],
            mirror: true,
            water: Water::Dry,
            hills: 0.0,
            woods: 0.35,
            town: 1.0,
        }),
    },
    Plan {
        file: "fpeight",
        name: "Eightfold Shore",
        theater: Theater::Temperate,
        size: (110, 104),
        design: Design::Classic(Classic {
            starts: &[(-0.32, -0.72), (-0.72, -0.28)],
            mirror: true,
            water: Water::Lake,
            hills: 0.4,
            woods: 0.6,
            town: 0.2,
        }),
    },
    // Width, height, seats, distance from centre, bearing in degrees.
    chart(
        "fpweir",
        "The Weir",
        Theater::Temperate,
        (86, 70),
        (2, 34, 0.0),
        Weir,
    ),
    chart(
        "fpglass",
        "Glassworks",
        Theater::NewUrban,
        (76, 76),
        (2, 38, 45.0),
        Glass,
    ),
    chart(
        "fpmoth",
        "Moth Wings",
        Theater::Snow,
        (86, 92),
        (2, 36, 90.0),
        Moth,
    ),
    chart(
        "fpsun",
        "Sun Dog",
        Theater::Desert,
        (90, 68),
        (2, 36, 0.0),
        Sun,
    ),
    chart(
        "fpkite",
        "Kite String",
        Theater::Lunar,
        (88, 88),
        (3, 35, -90.0),
        Kite,
    ),
    chart(
        "fpdelta",
        "Heron Delta",
        Theater::Temperate,
        (92, 92),
        (3, 37, 9.0),
        Delta,
    ),
    chart(
        "fpgrid",
        "Night Tram",
        Theater::NewUrban,
        (88, 88),
        (4, 43, 45.0),
        Tram,
    ),
    chart(
        "fpclaw",
        "Crab Pots",
        Theater::Temperate,
        (98, 98),
        (4, 38, 0.0),
        Crab,
    ),
    chart(
        "fpfold",
        "Paper Mountains",
        Theater::Snow,
        (86, 86),
        (4, 42, 45.0),
        Fold,
    ),
    chart(
        "fptank",
        "Tank Farm",
        Theater::Desert,
        (98, 98),
        (4, 39, 0.0),
        Tank,
    ),
    chart(
        "fpstar",
        "Evening Star",
        Theater::Lunar,
        (104, 104),
        (5, 43, -90.0),
        Star,
    ),
    chart(
        "fpfan",
        "Silk Fans",
        Theater::Urban,
        (106, 106),
        (5, 45, 9.0),
        Fan,
    ),
    chart(
        "fphive",
        "Honeycomb",
        Theater::Desert,
        (108, 108),
        (6, 46, 29.0),
        Hive,
    ),
    chart(
        "fptune",
        "Tuning Forks",
        Theater::Snow,
        (110, 110),
        (6, 48, 30.0),
        Fork,
    ),
    chart(
        "fpring",
        "Closing Time",
        Theater::Urban,
        (106, 106),
        (6, 45, 0.0),
        Bell,
    ),
    chart(
        "fpleaf",
        "Water Lilies",
        Theater::Temperate,
        (116, 116),
        (7, 51, -90.0),
        Lily,
    ),
    chart(
        "fpgear",
        "Escapement",
        Theater::NewUrban,
        (116, 116),
        (7, 51, 0.0),
        Gear,
    ),
    chart(
        "fppier",
        "Breakwater",
        Theater::Urban,
        (118, 118),
        (8, 56, 22.5),
        Pier,
    ),
    chart(
        "fpnova",
        "Redshift",
        Theater::Lunar,
        (120, 120),
        (8, 56, 22.5),
        Nova,
    ),
    chart(
        "fpwind",
        "Wind Rose",
        Theater::Snow,
        (120, 120),
        (8, 56, 22.5),
        Wind,
    ),
];

/// Levels at the corner points of the cells.
struct Shades {
    kind: Vec<Ground>,
    tone: Vec<u8>,
    depth: Vec<u8>,
    /// How a hill is lit there, 0 on level ground.
    light: Vec<i8>,
}

/// A generated battlefield.
#[derive(Clone, Debug)]
pub struct Field {
    plan: Plan,
    /// The start cells.
    pub starts: Vec<(i32, i32)>,
    side: i32,
    heights: Vec<u8>,
    wet: Vec<bool>,
    /// Overlay positions and stages.
    ore: Vec<(i32, i32, u8, u8)>,
    lodes: Vec<(i32, i32)>,
    objects: Vec<(i32, i32, String)>,
    houses: Vec<(i32, i32, &'static str)>,
    cars: Vec<(i32, i32, &'static str)>,
    people: Vec<(i32, i32, &'static str)>,
    ground: Vec<Ground>,
    /// Cells where a road gives out, and how far from its end they lie.
    ends: Vec<(i32, i32, i32)>,
}

impl Field {
    /// Returns the human-readable tactical features present on this generated
    /// battlefield (capturable tech buildings, crystal gems, water, and
    /// renewable ore lodes) for the hosted Battlefields Atlas.
    pub fn site_features(&self) -> Vec<&'static str> {
        let mut features = Vec::new();
        if self.houses.iter().any(|&(_, _, id)| id == "CVPUMP") {
            features.push("Oil Pump");
        }
        if self.houses.iter().any(|&(_, _, id)| id == "CVINFI") {
            features.push("Infirmary");
        }
        if self.houses.iter().any(|&(_, _, id)| id == "CVWORX") {
            features.push("Workshop");
        }
        if self.ore.iter().any(|&(_, _, id, _)| id >= 27) {
            features.push("Crystal Gems");
        }
        if self.wet.iter().filter(|&&w| w).count() >= 120 {
            features.push("Water");
        }
        if !self.lodes.is_empty() {
            features.push("Renewable Ore");
        }
        features
    }
}

impl Plan {
    /// Whether a cell exists.
    // spec: S-0009 claim 1 (legal cells)
    fn legal(&self, x: i32, y: i32) -> bool {
        let (w, h) = self.size;
        let (s, d) = (x + y, x - y);
        w < s && s <= w + 2 * h && -w < d && d < w
    }

    /// A cell's place from the middle, in parts of the half width and
    /// height.
    fn place(&self, x: i32, y: i32) -> (f32, f32) {
        let (w, h) = self.size;
        (
            (x - y) as f32 / w as f32,
            ((x + y) * 2 - 2 * w - 2 * h) as f32 / (2 * h) as f32,
        )
    }

    /// The cell at a place.
    fn cell(&self, (a, b): (f32, f32)) -> (i32, i32) {
        let (w, h) = (self.size.0 as f32, self.size.1 as f32);
        let (d, s) = (a * w, b * h + w + h);
        (
            ((s + d) / 2.0).round() as i32,
            ((s - d) / 2.0).round() as i32,
        )
    }

    fn mirrored(&self) -> bool {
        matches!(self.design, Design::Classic(Classic { mirror: true, .. }))
    }

    /// The places a place turns and mirrors into.
    fn group(&self, (a, b): (f32, f32)) -> Vec<(f32, f32)> {
        let all = if self.mirrored() {
            vec![(a, b), (-a, -b), (-a, b), (a, -b)]
        } else {
            vec![(a, b), (-a, -b)]
        };
        let mut out: Vec<(f32, f32)> = Vec::new();
        for p in all {
            if !out
                .iter()
                .any(|q| (q.0 - p.0).abs() + (q.1 - p.1).abs() < 0.02)
            {
                out.push(p);
            }
        }
        out
    }

    /// Noise that is the same at all the places of a group.
    fn even(&self, x: i32, y: i32, wave: f32, k: i32) -> f32 {
        let g = self.group(self.place(x, y));
        let n = g.len() as f32;
        g.iter()
            .map(|p| {
                let (cx, cy) = (p.0 * self.size.0 as f32, p.1 * self.size.1 as f32);
                smooth(cx / wave + 300.0, cy / wave + 300.0, k)
            })
            .sum::<f32>()
            / n
    }

    /// Grain that is the same at all the cells of a group.
    fn same(&self, x: i32, y: i32, k: i32) -> f32 {
        let (d, s) = (x - y, x + y - self.size.0 - self.size.1);
        let (d, s) = if self.mirrored() {
            (d.abs(), s.abs())
        } else {
            (d, s).max((-d, -s))
        };
        noise(d, s, k)
    }

    /// The cells a cell turns and mirrors into, itself first.
    fn twins(&self, (x, y): (i32, i32)) -> Vec<(i32, i32)> {
        let mid = self.size.0 + self.size.1;
        let (d, s) = (x - y, x + y - mid);
        let mut out: Vec<(i32, i32)> = Vec::new();
        let ways: &[(i32, i32)] = if self.mirrored() {
            &[(1, 1), (-1, -1), (-1, 1), (1, -1)]
        } else {
            &[(1, 1), (-1, -1)]
        };
        for (i, j) in ways {
            let (d, s) = (d * i, s * j + mid);
            let c = ((s + d) / 2, (s - d) / 2);
            if !out.contains(&c) {
                out.push(c);
            }
        }
        out
    }

    fn waters(&self, water: Water, x: i32, y: i32, starts: &[(i32, i32)]) -> bool {
        let (a, b) = self.place(x, y);
        let n = self.even(x, y, 7.0, 11) - 0.5;
        let near = starts
            .iter()
            .map(|s| (((s.0 - x).pow(2) + (s.1 - y).pow(2)) as f32).sqrt())
            .fold(f32::MAX, f32::min);
        if near < 13.0 {
            return false;
        }
        // Coves and spits: a finer wave on every bank.
        let cove = self.even(x, y, 2.7, 13) - 0.5;
        match water {
            Water::Dry => false,
            // Two waves over each other, so that no pool shows the grid
            // that either is drawn on.
            Water::Pools => {
                0.62 * self.even(x, y, 9.0, 12) + 0.38 * self.even(x, y, 5.3, 14) + 0.40 * cove
                    > 0.61
            }
            Water::Lake => (a * a * 1.3 + b * b * 1.3).sqrt() + 0.34 * n + 0.22 * cove < 0.34,
            Water::River => {
                // It runs down the middle, leaving three dry crossings.
                let bank = (a - 0.45 * b * (1.0 - b.abs())).abs() + 0.10 * n + 0.07 * cove;
                let ford = [0.0f32, 0.52, -0.52].iter().any(|f| (b - f).abs() < 0.10);
                bank < 0.10 && !ford
            }
            Water::Coast => {
                b.abs() + 0.24 * n + 0.18 * cove > 0.86
                    || (a.abs() < 0.16 + 0.2 * n + 0.08 * cove && b.abs() > 0.60)
            }
        }
    }

    /// Generates the battlefield.
    pub fn field(&self) -> Field {
        let classic = match self.design {
            Design::Atlas(chart) => return chart.field(*self),
            Design::Classic(c) => c,
        };
        let side = self.size.0 + self.size.1 + 2;
        let mut starts = Vec::new();
        // The first starts face each other.
        for k in 0..4 {
            for s in classic.starts {
                if let Some(c) = self.twins(self.cell(*s)).get(k) {
                    starts.push(*c);
                }
            }
        }
        let at = |x: i32, y: i32| (y * side + x) as usize;
        let n = (side * side) as usize;
        let near = |x: i32, y: i32, r: i32| {
            starts
                .iter()
                .any(|s| (s.0 - x).pow(2) + (s.1 - y).pow(2) <= r * r)
        };

        let mut wet = vec![false; n];
        for y in 0..side {
            for x in 0..side {
                wet[at(x, y)] = self.waters(classic.water, x, y, &starts);
            }
        }
        // The banks are worn smooth: no single cell juts out or bites in.
        for _ in 0..2 {
            let old = wet.clone();
            for y in 2..side - 2 {
                for x in 2..side - 2 {
                    let (mut sum, mut all) = (0, 0);
                    for dy in -2..=2i32 {
                        for dx in -2..=2i32 {
                            if dx * dx + dy * dy <= 5 {
                                all += 1;
                                sum += i32::from(old[at(x + dx, y + dy)]);
                            }
                        }
                    }
                    wet[at(x, y)] = !near(x, y, 12) && 2 * sum > all;
                }
            }
        }
        // Heights at the corners: terraces that keep off bases, water and
        // roads.
        let mut heights = vec![0u8; n];
        let road = self.roads(&starts, side, classic.town);
        if classic.hills > 0.0 {
            for y in 1..side - 1 {
                for x in 1..side - 1 {
                    let v = self.even(x, y, 11.0, 21);
                    let top = ((v - 0.62 + 0.14 * classic.hills) * 26.0).clamp(0.0, 3.0) as u8;
                    heights[at(x, y)] = top;
                }
            }
            let mut low = vec![false; n];
            for y in 0..side {
                for x in 0..side {
                    let (a, b) = self.place(x, y);
                    // A ragged rim, so that no ridge runs dead straight.
                    let rim = 0.30 * self.even(x, y, 3.5, 23);
                    if near(x, y, 15)
                        || road[at(x, y)]
                        || a.abs() + rim > 1.04
                        || b.abs() + rim > 1.0
                    {
                        low[at(x, y)] = true;
                    }
                    if wet[at(x, y)] {
                        for (i, j) in square(3) {
                            if (0..side).contains(&(x + i)) && (0..side).contains(&(y + j)) {
                                low[at(x + i, y + j)] = true;
                            }
                        }
                    }
                }
            }
            for (h, l) in heights.iter_mut().zip(&low) {
                if *l {
                    *h = 0;
                }
            }
            settle(&mut heights, side);
        }

        let mut f = Field::empty(*self, starts);
        f.heights = heights;
        f.wet = wet;
        f.paint_ground(&road);
        f.road_ends();
        f.place_ore(classic.starts);
        f.place_town(&road, classic.town);
        f.place_woods(&road, classic.woods);
        f
    }

    /// The cells of the roads: from each start to the middle.
    fn roads(&self, starts: &[(i32, i32)], side: i32, town: f32) -> Vec<bool> {
        let mut out = vec![false; (side * side) as usize];
        if town <= 0.0 {
            return out;
        }
        let mid = self.cell((0.0, 0.0));
        let mut mark = |x: i32, y: i32| {
            for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (a, b) = (x + i, y + j);
                if self.legal(a, b) {
                    out[(b * side + a) as usize] = true;
                }
            }
        };
        for s in starts {
            // First along x, then along y, starting outside the base.
            let (sx, sy) = ((mid.0 - s.0).signum(), (mid.1 - s.1).signum());
            let mut x = s.0 + sx * 10;
            while x != mid.0 && (mid.0 - x) * sx > 0 {
                mark(x, s.1);
                x += sx;
            }
            let mut y = s.1;
            while y != mid.1 && (mid.1 - y) * sy > 0 {
                mark(mid.0, y);
                y += sy;
            }
        }
        out
    }
}

fn square(r: i32) -> impl Iterator<Item = (i32, i32)> {
    (-r..=r).flat_map(move |i| (-r..=r).map(move |j| (i, j)))
}

/// Makes corner heights fit the slope shapes: neighbours differ by one at
/// most, and no cell is a saddle.
fn settle(h: &mut [u8], side: i32) {
    let at = |x: i32, y: i32| (y * side + x) as usize;
    loop {
        let mut changed = false;
        // Lower what stands too high; this ends, for heights only fall.
        for y in 0..side {
            for x in 0..side {
                for (i, j) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
                    let (a, b) = (x + i, y + j);
                    let o = if (0..side).contains(&a) && (0..side).contains(&b) {
                        h[at(a, b)]
                    } else {
                        0
                    };
                    if h[at(x, y)] > o + 1 {
                        h[at(x, y)] = o + 1;
                        changed = true;
                    }
                }
            }
        }
        for y in 0..side - 1 {
            for x in 0..side - 1 {
                let c = [at(x, y), at(x + 1, y), at(x + 1, y + 1), at(x, y + 1)];
                let v = c.map(|i| h[i]);
                let low = *v.iter().min().unwrap_or(&0);
                if !CORNERS[..17].contains(&v.map(|q| q - low)) {
                    let high = *v.iter().max().unwrap_or(&0);
                    for i in c {
                        if h[i] == high {
                            h[i] -= 1;
                        }
                    }
                    changed = true;
                }
            }
        }
        if !changed {
            return;
        }
    }
}

/// The hill cells that the maps of a theater need: slopes, then their feet.
pub fn banks(th: Theater) -> Vec<Bank> {
    banks_ref(th).to_vec()
}

/// Cached hill cells for `th`, computed once per theater across worker threads.
pub(crate) fn banks_ref(th: Theater) -> &'static [Bank] {
    use std::sync::OnceLock;
    static CACHE: [OnceLock<Vec<Bank>>; 6] = [const { OnceLock::new() }; 6];
    let idx = match th {
        Theater::Temperate => 0,
        Theater::Snow => 1,
        Theater::Urban => 2,
        Theater::Desert => 3,
        Theater::NewUrban => 4,
        Theater::Lunar => 5,
    };
    CACHE[idx].get_or_init(|| compute_banks(th))
}

fn compute_banks(th: Theater) -> Vec<Bank> {
    let mut all = BTreeSet::new();
    // Keep the original bank indices stable. New maps reuse these tiles
    // and the standard ramps, so only the map archive needs replacing.
    for plan in MAPS
        .iter()
        .filter(|p| p.theater == th && matches!(p.design, Design::Classic(_)))
    {
        let f = plan.field();
        let shades = f.shades();
        for y in 0..f.side - 1 {
            for x in 0..f.side - 1 {
                if plan.legal(x, y)
                    && let Some(b) = f.bank(&shades, x, y)
                {
                    all.insert((b.0 == [0; 4], b));
                }
            }
        }
    }
    all.into_iter().map(|b| b.1).collect()
}

impl Field {
    fn empty(plan: Plan, starts: Vec<(i32, i32)>) -> Self {
        let side = plan.size.0 + plan.size.1 + 2;
        let n = (side * side) as usize;
        Self {
            plan,
            starts,
            side,
            heights: vec![0; n],
            wet: vec![false; n],
            ore: Vec::new(),
            lodes: Vec::new(),
            objects: Vec::new(),
            houses: Vec::new(),
            cars: Vec::new(),
            people: Vec::new(),
            ground: vec![Ground::Clear; n],
            ends: Vec::new(),
        }
    }

    fn at(&self, x: i32, y: i32) -> usize {
        (y * self.side + x) as usize
    }

    fn corners(&self, x: i32, y: i32) -> [usize; 4] {
        [
            self.at(x, y),
            self.at(x + 1, y),
            self.at(x + 1, y + 1),
            self.at(x, y + 1),
        ]
    }

    /// Whether everything that stands on the ground stands on dry ground.
    pub fn dry(&self) -> bool {
        let spots = (self.cars.iter().chain(&self.people).map(|c| (c.0, c.1)))
            .chain(self.houses.iter().map(|h| (h.0, h.1)))
            .chain(self.ore.iter().map(|o| (o.0, o.1)))
            .chain(self.starts.iter().copied());
        spots.into_iter().all(|(x, y)| self.open(x, y))
    }

    /// The ore and gems within `r` cells of each start, in stages.
    pub fn riches(&self, r: i32) -> Vec<u32> {
        self.starts
            .iter()
            .map(|s| {
                self.ore
                    .iter()
                    .filter(|o| (o.0 - s.0).pow(2) + (o.1 - s.1).pow(2) <= r * r)
                    .map(|o| u32::from(o.3) + 1)
                    .sum()
            })
            .collect()
    }

    /// Whether a cell exists, lies flat and is dry.
    fn open(&self, x: i32, y: i32) -> bool {
        self.plan.legal(x, y) && {
            let c = self.corners(x, y);
            c.iter()
                .all(|&i| self.heights[i] == self.heights[c[0]] && !self.wet[i])
        }
    }

    /// Whether a cell is on the part of the map where play happens.
    fn inside(&self, x: i32, y: i32) -> bool {
        let (a, b) = self.plan.place(x, y);
        a.abs() < 0.88 && b.abs() < 0.82
    }

    fn near_start(&self, x: i32, y: i32, r: i32) -> bool {
        self.starts
            .iter()
            .any(|s| (s.0 - x).pow(2) + (s.1 - y).pow(2) <= r * r)
    }

    fn paint_ground(&mut self, road: &[bool]) {
        for y in 0..self.side - 1 {
            for x in 0..self.side - 1 {
                if !self.open(x, y) {
                    continue;
                }
                // In the city, lawns and yards fill whole blocks of cells,
                // counted from the middle of the map.
                let (a, b) = if self.plan.theater == Theater::NewUrban {
                    const BLOCK: i32 = 5;
                    let mid = self.plan.cell((0.0, 0.0));
                    let q =
                        |v: i32, m: i32| m + (v - m + if v < m { -2 } else { 2 }) / BLOCK * BLOCK;
                    (q(x, mid.0), q(y, mid.1))
                } else {
                    (x, y)
                };
                let e = |w: f32, k: i32| {
                    if self.plan.theater != Theater::NewUrban || k == 31 {
                        // Tongues and bays on every patch.
                        self.plan.even(x, y, w, k)
                            + 0.42 * (self.plan.even(x, y, 2.6, k + 9) - 0.5)
                            + 0.16 * (self.plan.even(x, y, 1.4, k + 19) - 0.5)
                    } else {
                        self.plan.even(a, b, w, k)
                    }
                };
                let g = if road[self.at(x, y)] {
                    Ground::Pave
                } else if e(6.0, 31) > 0.62 && self.plan.theater != Theater::NewUrban {
                    Ground::Rough
                } else if e(8.0, 32) > 0.63 {
                    Ground::Sand
                } else if e(7.0, 33) > 0.62 {
                    Ground::Green
                } else if e(6.0, 31) > 0.62 {
                    // In the city, wear stops where laid ground begins.
                    if e(6.0, 31) > 0.72 {
                        Ground::Rough
                    } else {
                        Ground::Clear
                    }
                } else {
                    Ground::Clear
                };
                let i = self.at(x, y);
                self.ground[i] = g;
            }
        }
    }

    /// The cells beyond the last paved ones of each road, where it gives
    /// out in three steps.
    fn road_ends(&mut self) {
        let paved =
            |f: &Field, x: i32, y: i32| f.plan.legal(x, y) && f.ground[f.at(x, y)] == Ground::Pave;
        let mut ends = Vec::new();
        for y in 1..self.side - 2 {
            for x in 1..self.side - 2 {
                for (i, j) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
                    // Two cells abreast with nothing ahead, and the road
                    // behind them.
                    let two = [(x, y), (x + j.abs(), y + i.abs())];
                    let last = two.iter().all(|c| {
                        paved(self, c.0, c.1)
                            && paved(self, c.0 - 2 * i, c.1 - 2 * j)
                            && !paved(self, c.0 + i, c.1 + j)
                    });
                    let wider = paved(self, x - j.abs(), y - i.abs())
                        || paved(self, x + 2 * j.abs(), y + 2 * i.abs());
                    if last && !wider {
                        for (c, k) in two.iter().flat_map(|c| (0..3).map(move |k| (c, k))) {
                            let (a, b) = (c.0 + i * (k + 1), c.1 + j * (k + 1));
                            if self.plan.legal(a, b) && self.open(a, b) {
                                ends.push((a, b, k));
                            }
                        }
                    }
                }
            }
        }
        for &(x, y, _) in &ends {
            let at = self.at(x, y);
            self.ground[at] = Ground::Clear;
        }
        self.ends = ends;
    }

    fn ore_patch(&mut self, (cx, cy): (i32, i32), r: f32, first: u8, lode: bool, seed: i32) {
        for (i, j) in square(r.ceil() as i32 + 1) {
            let (x, y) = (cx + i, cy + j);
            let d = ((i * i + j * j) as f32).sqrt() + 1.3 * (self.plan.same(x, y, seed) - 0.5);
            if d > r || !self.plan.legal(x, y) || !self.open(x, y) || (i, j) == (0, 0) && lode {
                continue;
            }
            if self.near_start(x, y, 7) || self.ore.iter().any(|o| (o.0, o.1) == (x, y)) {
                continue;
            }
            let at = self.at(x, y);
            if self.ground[at] == Ground::Pave {
                continue;
            }
            // Ore lies in a bed of bare, worked soil; in the city on slabs.
            self.ground[at] = if self.plan.theater == Theater::NewUrban {
                Ground::Clear
            } else {
                Ground::Sand
            };
            let stage = ((1.0 - d / (r + 0.5)) * 12.0).clamp(2.0, 11.0) as u8;
            // spec: S-0112 claim 4 (the body type of a resource cell)
            let kind = first + (x.wrapping_mul(y) % 12) as u8;
            self.ore.push((x, y, kind, stage));
        }
        if lode && self.open(cx, cy) {
            self.lodes.push((cx, cy));
        }
    }

    fn place_ore(&mut self, starts: &[(f32, f32)]) {
        const ORE: u8 = 102;
        const GEMS: u8 = 27;
        let plan = self.plan;
        // Beside each base, turned toward the nearer edge of the map.
        for s in starts.iter().map(|p| plan.cell(*p)) {
            let (a, b) = plan.place(s.0, s.1);
            let mut best: Option<(i32, (i32, i32))> = None;
            for k in 0..24 {
                let t = k as f32 * std::f32::consts::TAU / 24.0;
                let c = (s.0 + (12.0 * t.cos()) as i32, s.1 + (12.0 * t.sin()) as i32);
                let free = square(5)
                    .filter(|(i, j)| {
                        let (x, y) = (c.0 + i, c.1 + j);
                        self.plan.legal(x, y)
                            && self.inside(x, y)
                            && self.open(x, y)
                            && self.ground[self.at(x, y)] != Ground::Pave
                    })
                    .count() as i32;
                let (p, q) = plan.place(c.0, c.1);
                let out = ((p.abs() - a.abs()) * 60.0 + (q.abs() - b.abs()) * 20.0) as i32;
                let score = free * 4 + out;
                if best.is_none_or(|x| score > x.0) {
                    best = Some((score, c));
                }
            }
            // A start on an axis is fewer places than its patch has twins;
            // it takes one patch.
            let bases = plan.twins(s).len();
            for c in best
                .map_or(Vec::new(), |b| plan.twins(b.1))
                .into_iter()
                .take(bases)
            {
                self.ore_patch(c, 4.6, ORE, true, 41);
            }
        }
        // Between the bases: further ore, and crystal nearer the middle.
        for (place, r, first, lode) in [
            ((0.30, 0.10), 3.6, ORE, true),
            ((0.12, 0.44), 2.6, GEMS, false),
            ((0.0, 0.70), 3.6, ORE, true),
            ((0.80, 0.14), 3.4, ORE, true),
            ((0.42, 0.24), 2.4, GEMS, false),
        ] {
            let mut c = plan.cell(place);
            // Slide off water and slopes.
            let ok = |f: &Field, c: (i32, i32)| {
                square(2)
                    .filter(|(i, j)| f.plan.legal(c.0 + i, c.1 + j) && f.open(c.0 + i, c.1 + j))
                    .count()
                    >= 22
            };
            let q = c;
            for tries in 0..60 {
                if plan.twins(c).iter().all(|c| ok(self, *c)) {
                    break;
                }
                let t = tries as f32 * 0.9;
                c = (
                    q.0 + (t * 0.35 * t.cos()) as i32,
                    q.1 + (t * 0.35 * t.sin()) as i32,
                );
            }
            let twins = plan.twins(c);
            // Where starts are not all twins, none may have a patch to itself.
            let apart = if starts.len() > 1 { 22 } else { 13 };
            let fit = |c: &(i32, i32)| {
                ok(self, *c) && !self.near_start(c.0, c.1, apart) && self.inside(c.0, c.1)
            };
            if twins.iter().all(fit) {
                for c in twins {
                    self.ore_patch(c, r, first, lode, 43);
                }
            }
        }
    }

    /// Whether a `w` by `h` lot is free.
    fn lot(&self, x: i32, y: i32, w: i32, h: i32) -> bool {
        (-1..=h).all(|j| {
            (-1..=w).all(|i| {
                let (a, b) = (x + i, y + j);
                self.plan.legal(a, b)
                    && self.open(a, b)
                    && self.ground[self.at(a, b)] != Ground::Pave
                    && !self.ore.iter().any(|o| (o.0, o.1) == (a, b))
                    && !self
                        .houses
                        .iter()
                        .any(|o| (o.0 - a).abs() < 2 && (o.1 - b).abs() < 2)
            })
        })
    }

    fn place_town(&mut self, road: &[bool], town: f32) {
        let plan = self.plan;
        // The buildings worth capturing, in fair places.
        for (place, id) in [
            ((0.22, 0.30), "CVPUMP"),
            ((0.10, 0.12), "CVINFI"),
            ((0.55, 0.05), "CVWORX"),
            ((0.48, 0.36), "CVPUMP"),
        ] {
            for p in plan.group(place) {
                let c = plan.cell(p);
                let spot = (0..90)
                    .map(|k| {
                        let t = k as f32 * 0.8;
                        (
                            c.0 + (t * 0.16 * t.cos()) as i32,
                            c.1 + (t * 0.16 * t.sin()) as i32,
                        )
                    })
                    .find(|q| {
                        self.lot(q.0, q.1, 2, 2)
                            && !self.near_start(q.0, q.1, 13)
                            && self.inside(q.0, q.1)
                    });
                if let Some((x, y)) = spot {
                    self.houses.push((x, y, id));
                }
            }
        }
        let kinds: &[&str] = match plan.theater {
            Theater::Urban => &[
                "CVCOTT", "CVFLAT", "CVSHOP", "CVCOTT", "CVTERR", "CVSTR2", "CVCOTT", "CVCINE",
                "CVTWR2", "CVSHP2", "CVCOTT", "CVROTU", "CVHOTL", "CVFLT2", "CVSTOR", "CVCOTT",
                "CVTER2", "CVHTL2",
            ],
            Theater::NewUrban => &[
                "CVFLAT", "CVHTL2", "CVTOWR", "CVSHP2", "CVCINE", "CVTER2", "CVSTOR", "CVROTU",
                "CVSHOP", "CVTWR2", "CVHOTL", "CVFLT2", "CVTERR", "CVSTR2",
            ],
            Theater::Lunar => &[],
            _ => &["CVFARM", "CVCOTT", "CVCOTT", "CVCIST", "CVRUIN"],
        };
        let mut k = 0;
        for y in 1..self.side - 2 {
            for x in 1..self.side - 2 {
                if !plan.legal(x, y) || !self.inside(x, y) || self.near_start(x, y, 14) {
                    continue;
                }
                // Along the roads.
                let beside = [(-1, 0), (0, -1), (2, 0), (0, 2)].iter().any(|(i, j)| {
                    let (a, b) = (x + i, y + j);
                    a >= 0 && b >= 0 && a < self.side && b < self.side && road[self.at(a, b)]
                });
                if beside
                    && !kinds.is_empty()
                    && noise(x, y, 51) < 0.55 * town
                    && self.lot_beside_road(x, y)
                {
                    self.houses.push((x, y, kinds[k % kinds.len()]));
                    k += 1;
                } else if road[self.at(x, y)] && self.open(x, y) && noise(x, y, 52) < 0.025 {
                    self.cars.push((
                        x,
                        y,
                        if noise(x, y, 53) < 0.6 {
                            "CVCAR"
                        } else {
                            "CVLORRY"
                        },
                    ));
                } else if beside && self.open(x, y) && noise(x, y, 54) < 0.05 * town {
                    self.people
                        .push((x, y, ["CVMAN", "CVWOMAN", "CVWORK"][k % 3]));
                }
            }
        }
        // Clear the lots of growth.
        for (x, y, _) in self.houses.clone() {
            for (i, j) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let at = self.at(x + i, y + j);
                if self.ground[at] != Ground::Pave {
                    self.ground[at] = Ground::Clear;
                }
            }
        }
    }

    fn lot_beside_road(&self, x: i32, y: i32) -> bool {
        [(0, 0), (1, 0), (0, 1), (1, 1)].iter().all(|(i, j)| {
            let (a, b) = (x + i, y + j);
            self.plan.legal(a, b)
                && self.open(a, b)
                && self.ground[self.at(a, b)] != Ground::Pave
                && !self.ore.iter().any(|o| (o.0, o.1) == (a, b))
        }) && !self
            .houses
            .iter()
            .any(|o| (o.0 - x).abs() < 4 && (o.1 - y).abs() < 4)
    }

    fn place_woods(&mut self, road: &[bool], woods: f32) {
        let plan = self.plan;
        for y in 1..self.side - 2 {
            for x in 1..self.side - 2 {
                if !plan.legal(x, y)
                    || !self.open(x, y)
                    || road[self.at(x, y)]
                    || self.near_start(x, y, 13)
                {
                    continue;
                }
                let busy =
                    self.ore
                        .iter()
                        .chain(&[])
                        .any(|o| (o.0 - x).abs() < 2 && (o.1 - y).abs() < 2)
                        || self.lodes.contains(&(x, y))
                        || self.houses.iter().any(|h| {
                            (-1..=2).contains(&(x - h.0)) && (-1..=2).contains(&(y - h.1))
                        });
                if busy {
                    continue;
                }
                let v = plan.even(x, y, 6.0, 61);
                let r = noise(x, y, 62);
                let dense = ((v - 0.72 + 0.22 * woods) * 4.0).clamp(0.0, 0.6);
                if r < dense + 0.008 {
                    let n =
                        (noise(x, y, 63) * terrain::PLANTS as f32) as usize % terrain::PLANTS + 1;
                    self.objects.push((x, y, format!("TREE{n:02}")));
                } else if r > 0.993 {
                    self.objects.push((
                        x,
                        y,
                        format!("ROCK{:02}", (noise(x, y, 64) * 3.0) as i32 % 3 + 1),
                    ));
                }
            }
        }
    }

    /// The corner levels that [`Field::tile`] blends: the ground kind, the
    /// tone and the depth of the water at each corner point.
    fn shades(&self) -> Shades {
        let n = self.side;
        let around =
            |x: i32, y: i32| [(-1, -1), (0, -1), (0, 0), (-1, 0)].map(|(i, j)| (x + i, y + j));
        let within = |(x, y): (i32, i32)| x >= 0 && y >= 0 && x < n - 1 && y < n - 1;
        // Plain cells: flat, dry and unpaved.
        let plain = |c: (i32, i32)| {
            within(c)
                && self.open(c.0, c.1)
                && self.ground[self.at(c.0, c.1)] != Ground::Pave
                && !self.ends.iter().any(|e| (e.0, e.1) == c)
        };
        // Slopes blend into plain cells about them, not into roads and shores.
        let mut light = vec![0i8; self.ground.len()];
        let high =
            |x: i32, y: i32| f32::from(self.heights[self.at(x.clamp(0, n - 1), y.clamp(0, n - 1))]);
        let hill = |c: (i32, i32)| {
            within(c)
                && self.shape(c.0, c.1) > 0
                && !self.corners(c.0, c.1).iter().any(|&i| self.wet[i])
        };
        for y in 0..n {
            for x in 0..n {
                if around(x, y)
                    .into_iter()
                    .all(|c| !within(c) || plain(c) || hill(c))
                {
                    light[self.at(x, y)] = terrain::lit(
                        (high(x + 1, y) - high(x - 1, y)) / 2.0,
                        (high(x, y + 1) - high(x, y - 1)) / 2.0,
                    );
                }
            }
        }
        let mut kind = self.ground.clone();
        for y in 0..n {
            for x in 0..n {
                let on_hill = |c: (i32, i32)| {
                    within(c) && self.corners(c.0, c.1).iter().any(|&i| light[i] != 0)
                };
                if !around(x, y).into_iter().all(|c| plain(c) && !on_hill(c)) {
                    kind[self.at(x, y)] = Ground::Clear;
                }
            }
        }
        // A cell blends one kind into plain ground, never two into each other.
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let c = self.corners(x, y);
                let find = |f: &dyn Fn(Ground) -> bool| c.iter().map(|&i| kind[i]).find(|&k| f(k));
                // Lawns and yards keep their outline against wear.
                let first = find(&|k| k != Ground::Clear && k != Ground::Rough)
                    .or_else(|| find(&|k| k != Ground::Clear));
                for i in c {
                    if Some(kind[i]) != first {
                        kind[i] = Ground::Clear;
                    }
                }
            }
        }
        let mut tone = vec![1u8; kind.len()];
        let mut depth = vec![0u8; kind.len()];
        for y in 0..n {
            for x in 0..n {
                let even = around(x, y).into_iter().all(|c| {
                    plain(c)
                        && self
                            .corners(c.0, c.1)
                            .iter()
                            .all(|&i| kind[i] == Ground::Clear)
                });
                // Tone and depth are only seen: they need not match from side
                // to side as the lie of the land must.
                let free =
                    |wave: f32, k: i32| smooth(x as f32 / wave + 70.0, y as f32 / wave + 70.0, k);
                let e = free(5.0, 35);
                if even && e < 0.40 {
                    tone[self.at(x, y)] = 0;
                } else if even && e > 0.60 {
                    tone[self.at(x, y)] = 2;
                }
                let wet = |r: i32| {
                    square(r).all(|(i, j)| {
                        let (a, b) = (x + i, y + j);
                        a < 0 || b < 0 || a >= n || b >= n || self.wet[self.at(a, b)]
                    })
                };
                // The bed falls away in bays and tongues, here at once and
                // there after a long shallow.
                let bed = 0.65 * free(4.0, 36) + 0.35 * free(1.9, 37);
                let shelf = 1 + (4.6 * (bed - 0.30).max(0.0)) as i32;
                let deep = shelf + 1 + (5.0 * free(5.5, 38)) as i32;
                // Banks lie under the open water too, so that no lake is one
                // dark field.
                let bank = 0.6 * free(6.5, 41) + 0.4 * free(3.0, 42) > 0.55;
                depth[self.at(x, y)] = u8::from(wet(shelf)) + u8::from(wet(deep) && !bank);
            }
        }
        // The feet of hills are of the middle tone.
        for y in 0..n - 1 {
            for x in 0..n - 1 {
                let c = self.corners(x, y);
                if c.iter().any(|&i| light[i] != 0) {
                    for i in c {
                        tone[i] = 1;
                    }
                }
            }
        }
        Shades {
            kind,
            tone,
            depth,
            light,
        }
    }

    /// The slope shape of a cell.
    fn shape(&self, x: i32, y: i32) -> usize {
        let h = self.corners(x, y).map(|i| self.heights[i]);
        let low = *h.iter().min().unwrap_or(&0);
        CORNERS
            .iter()
            .position(|s| *s == h.map(|v| v - low))
            .unwrap_or(0)
    }

    /// The hill cell to draw at a place, if it is one.
    fn bank(&self, shades: &Shades, x: i32, y: i32) -> Option<Bank> {
        let c = self.corners(x, y);
        let light = c.map(|i| shades.light[i]);
        let shape = self.shape(x, y);
        let plain = shape > 0
            || self.open(x, y)
                && self.ground[c[0]] != Ground::Pave
                && !self.ends.iter().any(|e| (e.0, e.1) == (x, y));
        (plain && (shape > 0 || light != [0; 4])).then_some((CORNERS[shape], light))
    }

    /// The tile and level of a cell; `banks` are those of its theater.
    fn tile(&self, shades: &Shades, banks: &[Bank], x: i32, y: i32) -> (i32, u8) {
        if let Some(i) = self
            .bank(shades, x, y)
            .and_then(|b| banks.iter().position(|a| *a == b))
        {
            let low = self.corners(x, y).map(|i| self.heights[i]);
            return (
                terrain::first_bank() + i as i32,
                *low.iter().min().unwrap_or(&0),
            );
        }
        let three =
            |l: &[u8], c: [usize; 4]| c.iter().rev().fold(0, |n, &i| 3 * n + i32::from(l[i]));
        let c = self.corners(x, y);
        let h = c.map(|i| self.heights[i]);
        let low = *h.iter().min().unwrap_or(&0);
        let shape = CORNERS
            .iter()
            .position(|s| *s == h.map(|v| v - low))
            .unwrap_or(0);
        if shape > 0 {
            return (terrain::first("ramp") + shape as i32 - 1, low);
        }
        let m: usize = c
            .iter()
            .enumerate()
            .map(|(i, &k)| usize::from(self.wet[k]) << i)
            .sum();
        let k = (x * 7 + y * 13) as usize;
        if m == 15 {
            let t = three(&shades.depth, c);
            return if t % 40 == 0 {
                (terrain::open_water(t / 40, x, y), low)
            } else {
                (terrain::first("dep") + t, low)
            };
        }
        if m > 0 {
            return (terrain::first("shr") + ((m - 1) * 3 + k % 3) as i32, low);
        }
        let kind = self.ground[c[0]];
        if let Some(e) = self.ends.iter().find(|e| (e.0, e.1) == (x, y)) {
            return (terrain::first("pae") + e.2, low);
        }
        if kind != Ground::Pave {
            let patch = c
                .iter()
                .map(|&i| shades.kind[i])
                .find(|&k| k != Ground::Clear);
            let stem = match patch {
                Some(Ground::Rough) => "rgm",
                Some(Ground::Sand) => "sdm",
                Some(Ground::Green) => "gnm",
                _ => {
                    let t = three(&shades.tone, c);
                    let tile = if t == 40 {
                        terrain::first("clx") + terrain::plain(x, y)
                    } else {
                        terrain::first("ton") + t
                    };
                    return (tile, low);
                }
            };
            let m: usize = c
                .iter()
                .enumerate()
                .map(|(i, &k)| usize::from(shades.kind[k] != Ground::Clear) << i)
                .sum();
            return (terrain::first(stem) + m as i32, low);
        }
        let stem = "pav";
        let out = |i: i32, j: i32| {
            let (a, b) = (x + i, y + j);
            a < 0 || b < 0 || a >= self.side || b >= self.side || self.ground[self.at(a, b)] != kind
        };
        // spec: S-0010 (the edge tile of a ground kind by its outside neighbours)
        let m = i32::from(out(0, -1))
            + 2 * i32::from(out(1, 0))
            + 4 * i32::from(out(0, 1))
            + 8 * i32::from(out(-1, 0));
        if m == 0 {
            (terrain::first(stem), low)
        } else {
            (terrain::first(&format!("{stem}l")) + m, low)
        }
    }

    /// The map file.
    pub fn text(&self) -> Vec<u8> {
        let plan = self.plan;
        let (w, h) = plan.size;
        let mut records = Vec::new();
        let shades = self.shades();
        let banks = banks_ref(plan.theater);
        for y in 0..self.side - 1 {
            for x in 0..self.side - 1 {
                if plan.legal(x, y) {
                    let (tile, level) = self.tile(&shades, banks, x, y);
                    records.push(Record {
                        x: x as u16,
                        y: y as u16,
                        tile,
                        sub_tile: 0,
                        level,
                        ice: 0,
                    });
                }
            }
        }
        // spec: S-0009 claim 7 (a record of cell (0, 0) ends the stream)
        records.push(Record {
            x: 0,
            y: 0,
            tile: 0,
            sub_tile: 0,
            level: 0,
            ice: 0,
        });
        let mut ini = format!(
            "; A map of the Glasnost free pack.\n[Basic]\nName={}\nNewINIFormat=4\nMinPlayers=2\nMaxPlayers={}\nGameMode=standard\nOfficial=yes\nMultiplayerOnly=1\nTiberiumGrowthEnabled=yes\n\
             [Map]\nSize=0,0,{w},{h}\nLocalSize=2,4,{},{}\nTheater={}\n",
            plan.name,
            self.starts.len(),
            w - 4,
            h - 10,
            plan.theater.name(),
        );
        let (ambient, red, green, blue) = match plan.theater {
            Theater::Temperate => (0.90, 1.0, 1.0, 0.98),
            Theater::Snow => (0.93, 1.0, 1.0, 0.97),
            Theater::Urban => (0.88, 1.02, 0.99, 0.95),
            Theater::Desert => (0.92, 1.04, 1.0, 0.93),
            Theater::NewUrban => (0.86, 0.98, 0.98, 1.03),
            Theater::Lunar => (0.88, 0.95, 0.97, 1.08),
        };
        let _ = write!(
            ini,
            "[Lighting]\nAmbient={ambient}\nRed={red}\nGreen={green}\nBlue={blue}\nGround=0\nLevel=0\nIonAmbient=.55\nIonRed=.6\nIonGreen=.8\nIonBlue=1.2\nIonGround=0\nIonLevel=.02\n[Waypoints]\n"
        );
        for (i, s) in self.starts.iter().enumerate() {
            let _ = writeln!(ini, "{i}={}", s.0 + 1000 * s.1);
        }
        let _ = writeln!(
            ini,
            "[Header]\nNumberStartingPoints={}\nStartX=0\nStartY=0\nWidth={w}\nHeight={h}",
            self.starts.len()
        );
        for (i, s) in self.starts.iter().enumerate() {
            let _ = writeln!(
                ini,
                "Waypoint{}={},{}",
                i + 1,
                (s.0 - s.1 + w) / 2,
                (s.0 + s.1 - w) / 2
            );
        }
        ini += "[Terrain]\n";
        for (x, y, t) in &self.objects {
            let _ = writeln!(ini, "{}={t}", x + 1000 * y);
        }
        for (x, y) in &self.lodes {
            let _ = writeln!(ini, "{}=LODE", x + 1000 * y);
        }
        ini += "[Structures]\n";
        for (i, (x, y, t)) in self.houses.iter().enumerate() {
            let _ = writeln!(
                ini,
                "{i}=Neutral,{t},256,{x},{y},64,None,0,0,1,0,0,None,None,None,0,0"
            );
        }
        ini += "[Units]\n";
        for (i, (x, y, t)) in self.cars.iter().enumerate() {
            let _ = writeln!(
                ini,
                "{i}=Neutral,{t},256,{x},{y},{},Sleep,None,0,-1,0,-1,0,0",
                (noise(*x, *y, 71) * 4.0) as i32 * 64
            );
        }
        ini += "[Infantry]\n";
        for (i, (x, y, t)) in self.people.iter().enumerate() {
            let _ = writeln!(
                ini,
                "{i}=Neutral,{t},256,{x},{y},{},Sleep,{},None,0,-1,0,0,0",
                i % 3 + 2,
                i % 8 * 32
            );
        }
        // spec: S-0009 (the preview is as wide and high as its size says)
        let (pw, ph) = (2 * w, h);
        let _ = writeln!(ini, "[Preview]\nSize=0,0,{pw},{ph}");
        let set = |f: fn(&(i32, i32, u8, u8)) -> u8| -> Vec<(usize, usize, u8)> {
            self.ore
                .iter()
                .map(|o| (o.0 as usize, o.1 as usize, f(o)))
                .collect()
        };
        MapText {
            ini,
            terrain: Some(record_bytes(&records)),
            overlay: Some(overlay_stream(255, &set(|o| o.2))),
            overlay_data: Some(overlay_stream(0, &set(|o| o.3))),
            preview: Some(self.preview(pw, ph)),
        }
        .text()
        .into_bytes()
    }

    /// The preview's pixels, red green blue.
    pub fn preview(&self, pw: i32, ph: i32) -> Vec<u8> {
        let (w, _) = self.plan.size;
        let th = self.plan.theater;
        let mut out = Vec::with_capacity((pw * ph * 3) as usize);
        for py in 0..ph {
            for px in 0..pw {
                // On the staggered grid, sample the lower half-row to keep
                // the entire top row inside the map. Preserve classic previews.
                let atlas = matches!(self.plan.design, Design::Atlas(_));
                let (d, s) = if atlas {
                    ((px - w).max(1 - w), 2 * py + w + 2)
                } else {
                    (px - w, 2 * py + w + 1)
                };
                let (x, y) = ((s + d).div_euclid(2), (s - d).div_euclid(2));
                let mut c = [0.0f32; 3];
                if self.plan.legal(x, y) && x + 1 < self.side && y + 1 < self.side {
                    let at = self.corners(x, y);
                    c = if at.iter().any(|&i| self.wet[i]) {
                        [0.12, 0.30, 0.48]
                    } else if atlas && self.ground[at[0]] == Ground::Pave {
                        if th == Theater::Snow {
                            [0.48, 0.42, 0.34]
                        } else {
                            [0.87, 0.82, 0.69]
                        }
                    } else {
                        th.ground(self.ground[at[0]], 0.37, 0.61, 0)
                    };
                    let up = f32::from(self.heights[at[2]]) - f32::from(self.heights[at[0]]);
                    c = c.map(|v| v * (1.0 + 0.10 * f32::from(self.heights[at[0]]) - 0.12 * up));
                    if let Some(o) = self.ore.iter().find(|o| (o.0, o.1) == (x, y)) {
                        c = if o.2 >= 102 {
                            [0.92, 0.68, 0.18]
                        } else {
                            [0.62, 0.52, 0.95]
                        };
                    } else if self.objects.iter().any(|o| (o.0, o.1) == (x, y)) {
                        c = c.map(|v| v * 0.6);
                    } else if self
                        .houses
                        .iter()
                        .any(|h| (0..2).contains(&(x - h.0)) && (0..2).contains(&(y - h.1)))
                    {
                        c = [0.62, 0.60, 0.58];
                    }
                }
                out.extend(c.map(|v| (v * 255.0).clamp(0.0, 255.0) as u8));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;
    use std::thread;

    #[test]
    fn banks_cache_isolation_concurrency_and_owned_copy() {
        const N: usize = terrain::THEATERS.len();
        let gate = Mutex::new(());
        let seen = thread::scope(|scope| {
            let mut workers = Vec::new();
            {
                // Release all workers before joining, even if a later spawn fails.
                let _start = gate.lock().unwrap();
                for tid in 0..2 * N {
                    let gate = &gate;
                    workers.push(scope.spawn(move || {
                        drop(gate.lock().unwrap_or_else(|e| e.into_inner()));
                        // Start two workers on each theater, then visit the
                        // others in opposite orders.
                        let mut slices: [&[Bank]; N] = [&[]; N];
                        for step in 0..N {
                            let i = if tid < N {
                                (tid + step) % N
                            } else {
                                (tid - step) % N
                            };
                            slices[i] = banks_ref(terrain::THEATERS[i]);
                        }
                        slices
                    }));
                }
            }
            workers
                .into_iter()
                .map(|w| w.join().unwrap())
                .collect::<Vec<_>>()
        });

        let cached = terrain::THEATERS.map(banks_ref);
        for (i, th) in terrain::THEATERS.into_iter().enumerate() {
            let expected = compute_banks(th);
            assert_eq!(cached[i], expected, "wrong hill banks for {th:?}");
            for worker in &seen {
                assert!(std::ptr::eq(worker[i], cached[i]), "cache miss for {th:?}");
            }
            if !cached[i].is_empty() {
                for other in &cached[..i] {
                    assert_ne!(
                        other.as_ptr(),
                        cached[i].as_ptr(),
                        "shared cache for {th:?}"
                    );
                }
            }

            // The public API returns an independent copy.
            let mut owned = banks(th);
            assert_eq!(owned, expected);
            owned.push(([9; 4], [9; 4]));
            assert_eq!(banks(th), expected);
            assert!(std::ptr::eq(banks_ref(th), cached[i]));
        }
    }
}
