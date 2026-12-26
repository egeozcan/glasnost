//! Twenty authored landscapes. Distances are in cells, measured before
//! isometric projection. Fold each point into its nearest player's sector
//! so even the three-, five- and seven-way maps share the same design.

use super::{Design, Field, Ground, Plan, Theater, noise, settle, smooth, square, terrain};
use std::f32::consts::{FRAC_1_SQRT_2, TAU};

#[derive(Clone, Copy, Debug)]
pub(super) enum Site {
    Weir,
    Glass,
    Moth,
    Sun,
    Kite,
    Delta,
    Tram,
    Crab,
    Fold,
    Tank,
    Star,
    Fan,
    Hive,
    Fork,
    Bell,
    Lily,
    Gear,
    Pier,
    Nova,
    Wind,
}
use Site::*;

#[derive(Clone, Copy, Debug)]
pub(super) struct Chart {
    site: Site,
    seats: usize,
    radius: f32,
    bearing: f32,
}

pub(super) const fn chart(
    file: &'static str,
    name: &'static str,
    theater: Theater,
    size: (i32, i32),
    (seats, radius, bearing): (usize, i32, f32),
    site: Site,
) -> Plan {
    Plan {
        file,
        name,
        theater,
        size,
        design: Design::Atlas(Chart {
            site,
            seats,
            radius: radius as f32,
            bearing: bearing.to_radians(),
        }),
    }
}

struct Sector {
    // Radial distance, then components along and across the home axis.
    r: f32,
    u: f32,
    v: f32,
    // Same coordinates relative to the nearest sector boundary.
    q: f32,
    e: f32,
}

impl Chart {
    fn step(self) -> f32 {
        TAU / self.seats as f32
    }

    fn sector(self, x: f32, y: f32) -> Sector {
        let r = x.hypot(y);
        let a = y.atan2(x) - self.bearing;
        let t = a - self.step() * (a / self.step()).round();
        let (s, c) = t.sin_cos();
        let (se, ce) = (self.step() * 0.5 - t.abs()).sin_cos();
        Sector {
            r,
            u: r * c,
            v: r * s,
            q: r * ce,
            e: r * se,
        }
    }

    // Water, paving and relief. A positive height is a contour, with
    // gradual slopes on its edges. Keep roads through passes level.
    fn features(self, p: Sector, grain: f32) -> (bool, bool, f32) {
        let Sector { r, u, v, q, e } = p;
        let b = v.abs();
        let ring = |mid: f32, width: f32| (r - mid).abs() < width;
        let circle = |x: f32, y: f32| (u - x).hypot(b - y);
        let edge = |x: f32, y: f32| (q - x).hypot(e - y);
        let terrace = |d: f32| d.clamp(0., 3.);
        let ripple = 2.8 * grain;
        match self.site {
            // A spillway with a dry service deck and two widely spaced fords.
            Weir => {
                let bed = (u - 3.8 * (v / 9.).sin()).abs();
                let wet = bed < 6. + ripple && b > 5. && (b - 29.).abs() > 4.5;
                let road = b < 1.7
                    || (b - 29.).abs() < 1.25 && u < 24.
                    || (u - 24.).abs() < 1.2 && b < 29.;
                (wet, road, terrace(11. - circle(16., 15.) + ripple))
            }
            // Two parallel cooling canals frame a long factory district.
            Glass => {
                let wet = (u - 11.).abs() < 3.8 && b < 35. && (b - 15.).abs() > 5.;
                let road = b < 1.6 && u > 16.
                    || (b - 15.).abs() < 1.7
                    || (u - 21.).abs() < 1.4 && b < 32.
                    || u < 1.6 && b < 36.;
                (wet, road, 0.)
            }
            // Four wings of meltwater. The short route runs along the body.
            Moth => {
                let wing = ((u - 12. - 0.30 * b) / 10.).hypot((b - 22.) / 15.);
                let wet = wing < 1. + 0.08 * grain || circle(4., 42.) < 5. + ripple;
                (
                    wet,
                    b < 1.4 || u < 1.25 && b < 34.,
                    terrace(6. - (r - 32.).abs() + ripple),
                )
            }
            // A sinking sun between parhelia. Dunes protect the outer road.
            Sun => {
                let wet = r < 11. + ripple || circle(0., 32.) < 5. + ripple;
                let road = ring(17., 1.5) || b < 1.5 && u > 17.;
                (
                    wet,
                    road,
                    terrace(6. - (b - 16. - 4. * (u / 5.).cos()).abs() + ripple),
                )
            }
            // Triangular raceway with three kite-shaped impact basins.
            Kite => {
                let crater = (q - 23.).abs() * 0.72 + e;
                let wet = crater < 8. + grain;
                let road = (q - 14.).abs() < 1.4 || b < 1.45 && u > 7.;
                (wet, road, terrace(5. - (crater - 13.).abs() + ripple))
            }
            // Braided tidal channels split around little islands of ore.
            Delta => {
                let braid = 8. * (-((q - 26.) / 11.).powi(2)).exp();
                let river = (e - braid).abs() < 3.4 + ripple && q > 12. && (q - 26.).abs() > 6.5;
                (
                    river || r > 60. + ripple * 2.,
                    ring(26., 1.3) || b < 1.4 && u < 27.,
                    terrace(10. - circle(21., 14.) + ripple),
                )
            }
            // A rectilinear tram network with a diamond interchange.
            Tram => {
                let wet = (u - 22.).abs() < 4. && b > 6. && b < 17.;
                let road = (u - 30.).abs() < 1.45
                    || (b - 10.).abs() < 1.3 && u < 30.
                    || b < 1.55 && u > 20.
                    || (q - 14.).abs() < 1.35;
                (wet, road, 0.)
            }
            // Open sea reaches deep between the claws; beach routes skirt
            // the central lagoon on both sides of each fishing village.
            Crab => {
                let wet = r < 9. + ripple
                    || r > 60. + ripple
                    || q > 30. + ripple && e < 8. + 0.35 * (q - 27.) + ripple;
                (
                    wet,
                    ring(16., 1.35) || b < 1.3 && u > 16.,
                    terrace(8. - circle(27., 17.) + ripple),
                )
            }
            // Snow ridges like accordion pleats between switchbacks.
            Fold => {
                let fold = (u - 0.64 * b).rem_euclid(16.);
                let wet = edge(32., 0.) < 7. + ripple || b < 4. + grain && u < 19. && u > 8.;
                let road = (b - 10. - 0.44 * (u - 21.).abs()).abs() < 1.7 || e < 1.6 && q < 21.;
                (wet, road, terrace(5. - (fold - 8.).abs() + ripple))
            }
            // Settling tanks in pairs. A square pipeline links the fields.
            Tank => {
                let wet = circle(21., 10.) < 5.6 || edge(44., 0.) < 8.;
                let road = (u - 30.).abs() < 1.4 || b < 1.6 && u < 31. || (u - 10.).abs() < 1.3;
                (wet, road, terrace(11. - edge(28., 0.) + ripple))
            }
            // Five long points of a flooded caldera with a causeway around it.
            Star => {
                let star = u + 1.65 * b;
                let wet = star < 25. + grain;
                let road = (q - 24.).abs() < 1.5 || e < 1.4 && q > 16. && q < 36.;
                (wet, road, terrace(6. - (star - 33.).abs() + ripple))
            }
            // Offset curved canals give every player a clockwise flank.
            Fan => {
                let curl = (v - 0.023 * (u - 14.).powi(2) + 4.).abs();
                let wet = curl < 3.8 && u > 14. && u < 39. || r > 63. + ripple;
                (
                    wet,
                    ring(11., 1.45) || (curl - 8.).abs() < 1.25 && u > 14. && u < 39.,
                    0.,
                )
            }
            // A six-cell salt pan cut into hexagons by raised causeways.
            Hive => {
                let hex = (u - 27.).abs().max(0.5 * (u - 27.).abs() + 0.866 * b);
                let wet = hex < 6. + grain || q < 8. + grain;
                let road = (hex - 11.).abs() < 1.45 || (q - 41.).abs() < 1.3;
                (wet, road, terrace(7. - edge(24., 0.) + ripple))
            }
            // Six parallel pairs of frozen fjords. March down the tines
            // or swing across the ends before entering the central snowfield.
            Fork => {
                let wet =
                    (b - 8.).abs() < 3.45 + ripple * 0.5 && u > 18. && u < 38. || r > 69. + ripple;
                (
                    wet,
                    b < 1.5 && u > 12. || ring(15., 1.4),
                    terrace(10. - edge(40., 0.) + ripple),
                )
            }
            // A clock dial inside a circumferential canal. The suburban
            // boulevards cross the water halfway between the starts.
            Bell => {
                let wet = ring(25., 4.) && e > 5.;
                let road = ring(34., 1.45) || ring(16., 1.5) || e < 1.4 && q > 9. && q < 36.;
                (wet, road, 0.)
            }
            // A floating garden. Each pair of pads touches at a gem bar.
            Lily => {
                let pad = (u - 40.).hypot(v);
                let wet = pad > 19. + ripple
                    && edge(39., 0.) > 9. + ripple
                    && r > 15. + ripple
                    && (b > 5.5 + grain || r > 56.);
                (
                    wet,
                    ring(11., 1.3) || b < 1.3 && u > 10. && u < 35.,
                    terrace(8. - circle(43., 16.) + ripple),
                )
            }
            // The gear teeth form alternating dry and flooded blocks.
            Gear => {
                let tooth = if v > 0. { 35. } else { 23. };
                let wet = r < 9. || (r - tooth).abs() < 4. && b > 4.5;
                let road = ring(16., 1.45) || ring(42., 1.5) || b < 1.5 && u > 15.;
                (wet, road, 0.)
            }
            // A harbour cut by long wharves. A customs square sits inland.
            Pier => {
                let wet = r > 73. + ripple
                    || q > 34. && e < 6. && (q - 49.).abs() > 5.
                    || u > 15. && u < 24. && b < 3.6;
                let road = ring(29., 1.6) || e < 1.45 && q < 30. || b < 1.5 && u > 28.;
                (wet, road, 0.)
            }
            // Spiral ejecta from a central impact, with a second belt of
            // small craters behind the ore fields.
            Nova => {
                let arm = (v + 0.58 * (u - 28.)).abs();
                let wet = r < 12. + ripple
                    || arm < 3.6 && u > 20. && u < 42.
                    || edge(63., 0.) < 6. + ripple;
                (wet, ring(46., 1.4), terrace(6. - (arm - 9.).abs() + ripple))
            }
            // Compass needles on the ice, alternating with fir valleys.
            Wind => {
                let wet = b < 5. - 0.25 * (u - 22.).abs() + grain && u > 17. && u < 40.
                    || edge(46., 0.) < 5.5 + ripple;
                let road = e < 1.45 && q < 38. || ring(37., 1.35);
                (wet, road, terrace(6. - (e - 8.).abs() + ripple))
            }
        }
    }
}

#[derive(Clone, Copy)]
enum Prize {
    Ore,
    Gems,
    Building(&'static str),
}

// A negative distance puts an objective on the line between neighbours.
// At zero, a single landmark is shared by the whole map.
type Lot = (i32, i32, Prize);

impl Site {
    fn lots(self) -> &'static [Lot] {
        use Prize::*;
        const PUMP: Prize = Building("CVPUMP");
        const WORKS: Prize = Building("CVWORX");
        const CLINIC: Prize = Building("CVINFI");
        match self {
            Weir => &[
                (14, 18, Ore),
                (-30, 0, Gems),
                (0, 0, WORKS),
                (10, -23, PUMP),
            ],
            Glass => &[
                (21, -23, Ore),
                (0, 0, Gems),
                (-25, 0, PUMP),
                (17, 12, WORKS),
            ],
            Moth => &[(32, 25, Ore), (-21, 0, Gems), (10, 4, CLINIC), (0, 0, PUMP)],
            Sun => &[
                (19, 20, Ore),
                (-22, 0, Gems),
                (10, -15, PUMP),
                (22, -24, WORKS),
            ],
            Kite => &[
                (-38, 0, Ore),
                (12, 5, Gems),
                (0, 0, WORKS),
                (-11, 0, CLINIC),
            ],
            Delta => &[
                (-26, 0, Ore),
                (13, -7, Gems),
                (0, 0, CLINIC),
                (18, 12, PUMP),
            ],
            Tram => &[
                (-39, 0, Ore),
                (-20, 0, Gems),
                (14, 5, CLINIC),
                (0, 0, WORKS),
            ],
            Crab => &[(-21, 0, Ore), (14, 5, Gems), (22, -13, PUMP)],
            Fold => &[(17, 12, Ore), (-45, 0, Gems), (0, 0, CLINIC), (9, 4, WORKS)],
            Tank => &[(-31, 0, Ore), (-15, 0, Gems), (14, -6, PUMP), (0, 0, PUMP)],
            Star => &[(-36, 0, Ore), (-18, 0, Gems), (22, 7, WORKS)],
            Fan => &[(-41, 0, Ore), (16, 6, Gems), (-23, 0, CLINIC), (0, 0, PUMP)],
            Hive => &[(-29, 0, Ore), (15, 0, Gems), (-46, 4, PUMP)],
            Fork => &[
                (-36, 0, Ore),
                (19, 0, Gems),
                (-16, 0, CLINIC),
                (0, 0, WORKS),
            ],
            Bell => &[(15, 0, Ore), (-36, 0, Gems), (0, 0, PUMP), (-10, 0, WORKS)],
            Lily => &[(-39, 0, Gems), (24, 0, Ore), (0, 0, CLINIC), (-12, 0, PUMP)],
            Gear => &[(-42, 0, Ore), (16, 0, Gems), (29, 0, WORKS)],
            Pier => &[(-49, 0, Ore), (-23, 0, Gems), (31, -6, PUMP), (0, 0, WORKS)],
            Nova => &[(32, 8, Ore), (-26, 0, Gems), (-47, 0, WORKS)],
            Wind => &[(-32, 0, Ore), (12, 0, Gems), (0, 0, CLINIC), (-58, 0, PUMP)],
        }
    }

    // Civil districts are repeated as groups, with equal buildings on
    // every approach. A gap through each group leaves the road open.
    fn district(self) -> &'static [Lot] {
        use Prize::Building as B;
        match self {
            Weir => &[
                (18, -25, B("CVFARM")),
                (22, -21, B("CVCOTT")),
                (16, -33, B("CVCOTT")),
            ],
            Glass => &[
                (5, 7, B("CVSTOR")),
                (5, 12, B("CVSTR2")),
                (5, 20, B("CVTOWR")),
                (5, 26, B("CVFLT2")),
                (24, 9, B("CVSHOP")),
                (24, 15, B("CVTERR")),
                (17, -8, B("CVFLAT")),
                (17, -14, B("CVSTOR")),
            ],
            Moth => &[(5, -10, B("CVCOTT")), (5, -15, B("CVFARM"))],
            Sun => &[(6, 20, B("CVRUIN")), (6, -24, B("CVCIST"))],
            Delta => &[(18, -13, B("CVFARM")), (23, -18, B("CVCOTT"))],
            Tram => &[
                (6, 2, B("CVROTU")),
                (14, -5, B("CVSHOP")),
                (11, 9, B("CVSHP2")),
                (26, 19, B("CVTOWR")),
                (21, 21, B("CVHTL2")),
                (34, -20, B("CVTERR")),
                (34, -25, B("CVCINE")),
            ],
            Crab => &[(18, -10, B("CVFARM")), (19, 12, B("CVCOTT"))],
            Fold => &[(-20, 4, B("CVRUIN")), (31, -15, B("CVCOTT"))],
            Tank => &[
                (15, 5, B("CVCIST")),
                (25, 18, B("CVCIST")),
                (25, -18, B("CVSTOR")),
            ],
            Fan => &[
                (10, -4, B("CVROTU")),
                (20, 11, B("CVSHOP")),
                (25, 7, B("CVTER2")),
                (29, 13, B("CVHOTL")),
            ],
            Hive => &[(21, 7, B("CVCIST")), (-39, 3, B("CVRUIN"))],
            Fork => &[(15, 5, B("CVRUIN")), (26, -11, B("CVCOTT"))],
            Bell => &[
                (7, 0, B("CVTOWR")),
                (19, -6, B("CVCINE")),
                (19, 6, B("CVSHOP")),
                (-31, 4, B("CVSHP2")),
                (-41, -4, B("CVTERR")),
            ],
            Lily => &[(30, 9, B("CVFARM")), (31, -9, B("CVCOTT"))],
            Gear => &[
                (21, 4, B("CVSTOR")),
                (29, 6, B("CVSTR2")),
                (34, -7, B("CVTOWR")),
                (-47, 4, B("CVFLT2")),
            ],
            Pier => &[
                (8, 0, B("CVROTU")),
                (25, -5, B("CVSTOR")),
                (33, 7, B("CVSTR2")),
                (-40, 9, B("CVTERR")),
            ],
            Wind => &[(-22, 4, B("CVRUIN"))],
            Kite | Star | Nova => &[],
        }
    }
}

type Cell = (i32, i32);

fn foundation(id: &str) -> (i32, i32) {
    crate::rules::CIVILS
        .iter()
        .find(|(_, key)| *key == id)
        .unwrap_or_else(|| panic!("unknown building {id}"))
        .0
        .size()
}

impl Chart {
    fn lots(self, mid: i32) -> Vec<(Cell, Prize)> {
        let mut out = vec![];
        for &(along, across, prize) in self.site.lots().iter().chain(self.site.district()) {
            for i in 0..if along == 0 { 1 } else { self.seats } {
                let t = self.bearing + self.step() * (i as f32 + if along < 0 { 0.5 } else { 0. });
                // A 2x2 building's centre is between cells.
                let half = if matches!(prize, Prize::Building(k) if foundation(k) == (2, 2)) {
                    0.5
                } else {
                    0.
                };
                let (s, c) = (t - std::f32::consts::FRAC_PI_4).sin_cos();
                let (u, v) = (along.abs() as f32, across as f32);
                let x = (u * c - v * s - half).round() as i32;
                let y = (u * s + v * c - half).round() as i32;
                // On the triangular raceway the diagonal grid favours
                // the north route to the workshop, and the south routes
                // to the two flank mines. Offset the pads to even the races.
                let shift = match (self.site, prize) {
                    (Kite, Prize::Building("CVWORX")) => 2,
                    (Kite, Prize::Ore) if x + y < 0 => -1,
                    _ => 0,
                };
                out.push(((mid + x + shift, mid + y + shift), prize));
            }
        }
        out
    }

    pub(super) fn field(self, plan: Plan) -> Field {
        let mid = (plan.size.0 + plan.size.1) / 2;
        // Put opposite seats first for games with fewer than all players.
        let mut starts = Vec::new();
        let mut mines = Vec::new();
        let order: &[usize] = match self.seats {
            2 => &[0, 1],
            3 => &[0, 1, 2],
            4 => &[0, 2, 1, 3],
            5 => &[0, 2, 4, 1, 3],
            6 => &[0, 3, 1, 4, 2, 5],
            7 => &[0, 3, 5, 1, 4, 6, 2],
            8 => &[0, 4, 2, 6, 1, 5, 3, 7],
            _ => unreachable!(),
        };
        for &i in order {
            let t = self.bearing + self.step() * i as f32 - std::f32::consts::FRAC_PI_4;
            let (s, c) = t.sin_cos();
            let x = mid + (c * self.radius).round() as i32;
            let y = mid + (s * self.radius).round() as i32;
            starts.push((x, y));
            // Choose an integer vector of fixed length, nearest to the
            // desired direction. All seats have the same walk to the mine.
            let turn = match self.site {
                Weir | Moth | Tram | Fan | Lily | Nova => 1.15,
                Glass | Sun | Delta | Fold | Star | Bell | Gear => -1.15,
                _ => 0.,
            };
            let (dy, dx) = (t + turn).sin_cos();
            let (a, b) = square(12)
                .filter(|(a, b)| a * a + b * b == 145)
                .max_by_key(|&(a, b)| ((a as f32 * dx + b as f32 * dy) * 1000.) as i32)
                .unwrap();
            mines.push((x + a, y + b));
        }
        let mut f = Field::empty(plan, starts);
        let lots = self.lots(mid);
        let position = |x: i32, y: i32, corner: f32| {
            self.sector(
                (x - y) as f32 * FRAC_1_SQRT_2,
                ((x + y - 2 * mid) as f32 - corner) * FRAC_1_SQRT_2,
            )
        };
        let seed = 100 + self.site as i32 * 10;
        let grain = |p: &Sector| smooth(p.u / 4. + 80., p.v / 4. + 80., seed) - 0.5;
        let mut roads = vec![false; f.wet.len()];
        for y in 1..f.side - 1 {
            for x in 1..f.side - 1 {
                let at = f.at(x, y);
                let p = position(x, y, 0.);
                let n = grain(&p);
                let (_, road, _) = self.features(p, n);
                roads[at] = road && !f.near_start(x, y, 9);
                let p = position(x, y, 1.);
                let n = grain(&p);
                let (wet, _, rise) = self.features(p, n);
                // Reserve flat, dry pads around the spawn and the authored
                // lots. Measure from corners, not the top cell of a tile.
                let dist = |(a, b): Cell| (2 * (x - a) - 1).pow(2) + (2 * (y - b) - 1).pow(2);
                if f.starts.iter().any(|&s| dist(s) <= 36 * 36)
                    || lots.iter().any(|&(c, k)| {
                        dist(c)
                            <= match k {
                                Prize::Ore => 10 * 10,
                                Prize::Gems => 8 * 8,
                                Prize::Building(_) => 6 * 6,
                            }
                    })
                {
                    continue;
                }
                f.wet[at] = wet;
                f.heights[at] = rise.round() as u8;
            }
        }
        // Keep slopes clear of water and paved cells.
        for y in 1..f.side - 1 {
            for x in 1..f.side - 1 {
                let at = f.at(x, y);
                if f.wet[at] || roads[at] {
                    for (i, j) in square(1) {
                        let k = f.at(x + i, y + j);
                        f.heights[k] = 0;
                    }
                }
            }
        }
        settle(&mut f.heights, f.side);
        for y in 1..f.side - 1 {
            for x in 1..f.side - 1 {
                if !f.open(x, y) {
                    continue;
                }
                let at = f.at(x, y);
                let p = position(x, y, 0.);
                let patch = smooth(p.u / 7. + 80., p.v / 7. + 80., seed + 1) + 0.4 * grain(&p);
                f.ground[at] = if roads[at] {
                    Ground::Pave
                } else if patch < 0.31 {
                    Ground::Sand
                } else if patch > 0.67 {
                    Ground::Green
                } else if patch > 0.57 && !f.near_start(x, y, 17) {
                    Ground::Rough
                } else {
                    Ground::Clear
                };
            }
        }
        for mine in mines {
            f.deposit(mine, 4.6, true);
        }
        for ((x, y), prize) in lots {
            match prize {
                Prize::Ore => f.deposit((x, y), 3.6, true),
                Prize::Gems => f.deposit((x, y), 2.65, false),
                Prize::Building(id) => {
                    f.houses.push((x, y, id));
                    for (a, b) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                        let at = f.at(x + a, y + b);
                        f.ground[at] = Ground::Clear;
                    }
                }
            }
        }
        f.groves(self, seed);
        f
    }
}

impl Field {
    // Stamp the same bed at every corresponding site. A central lode
    // replenishes ore, while gem pockets are finite.
    fn deposit(&mut self, (x, y): Cell, radius: f32, ore: bool) {
        if ore {
            self.lodes.push((x, y));
        }
        for (i, j) in square(radius.ceil() as i32) {
            let d = ((i * i + j * j) as f32).sqrt();
            if d > radius || ore && d == 0. {
                continue;
            }
            let (a, b) = (x + i, y + j);
            let at = self.at(a, b);
            self.ground[at] = Ground::Sand;
            let stage = ((1. - d / (radius + 0.5)) * 12.).clamp(2., 11.) as u8;
            // spec: S-0112 claim 4 (resource body).
            let kind = if ore { 102 } else { 27 } + (a * b % 12) as u8;
            self.ore.push((a, b, kind, stage));
        }
    }

    fn groves(&mut self, chart: Chart, seed: i32) {
        let mid = self.side / 2 - 1;
        let mut reserved = vec![false; self.wet.len()];
        for (x, y, kind, _) in &self.ore {
            // The fan's curving approaches need wider turning space for
            // groups to reach both sides of the shared ore fields.
            let margin = if matches!(chart.site, Fan) && *kind >= 102 {
                4
            } else {
                2
            };
            for (i, j) in square(margin) {
                reserved[self.at(x + i, y + j)] = true;
            }
        }
        for (x, y, _) in &self.houses {
            for (i, j) in square(3) {
                reserved[self.at(x + i, y + j)] = true;
            }
        }
        let density = match self.plan.theater {
            Theater::Temperate => 0.54,
            Theater::Snow => 0.44,
            Theater::Urban => 0.32,
            Theater::Desert => 0.23,
            Theater::NewUrban => 0.15,
            Theater::Lunar => 0.17,
        };
        for y in 1..self.side - 1 {
            for x in 1..self.side - 1 {
                if reserved[self.at(x, y)]
                    || !self.open(x, y)
                    || self.near_start(x, y, 17)
                    || square(1).any(|(i, j)| self.ground[self.at(x + i, y + j)] == Ground::Pave)
                {
                    continue;
                }
                let p = chart.sector(
                    (x - y) as f32 * FRAC_1_SQRT_2,
                    (x + y - 2 * mid) as f32 * FRAC_1_SQRT_2,
                );
                let patch = smooth(p.u / 5. + 80., p.v / 5. + 80., seed + 2);
                let chance = ((patch - 0.58) * 3.).clamp(0., 1.) * density;
                if noise(
                    (p.u * 2.).round() as i32,
                    (p.v * 2.).round() as i32,
                    seed + 3,
                ) < chance
                {
                    let k = noise(x, y, seed + 4);
                    let name = if self.plan.theater == Theater::Lunar || k < 0.18 {
                        format!("ROCK{:02}", 1 + (k * 29.) as usize % 3)
                    } else {
                        format!("TREE{:02}", 1 + (k * 100.) as usize % terrain::PLANTS)
                    };
                    self.objects.push((x, y, name));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests;
