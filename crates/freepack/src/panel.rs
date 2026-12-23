//! Icons, cursors, pips and the other small interface art.

use std::f32::consts::{PI, TAU};

use crate::buildings::{Role, Style};
use crate::font::{tiny, tiny_width};
use crate::palette::{HOUSE, LAMPS, Ramp};
use crate::rules::{self, SIDES};
use crate::solid::{Lens, Model, Picture, V, mat, noise, smooth};
use crate::{fx, infantry, sprite, units};

// The interface colours of the master palette.
const GREEN: u8 = 3;
const YELLOW: u8 = 4;
const RED: u8 = 5;
const BLUE: u8 = 6;
const INK: u8 = 2;
const WHITE: u8 = 15;

fn dither(x: i32, y: i32) -> f32 {
    const M: [f32; 16] = [
        0.0, 8.0, 2.0, 10.0, 12.0, 4.0, 14.0, 6.0, 3.0, 11.0, 1.0, 9.0, 15.0, 7.0, 13.0, 5.0,
    ];
    M[((x & 3) + 4 * (y & 3)) as usize] / 16.0
}

fn tone(r: Ramp, v: f32, x: i32, y: i32) -> u8 {
    r.at((v * 15.0 + dither(x, y)) as i32)
}

/// The backdrop of a side's icons.
fn backdrop(style: Option<Style>) -> Picture {
    let mut p = Picture::new(60, 48);
    for y in 0..48 {
        for x in 0..60 {
            let (u, v) = (x as f32 / 60.0, y as f32 / 48.0);
            let c = match style {
                Some(Style::Meridian) => {
                    // Clear sky with two rays over a pale floor.
                    let ray = ((u - 0.15 - v * 0.55) * 5.0).rem_euclid(1.0) < 0.35;
                    if v > 0.70 {
                        tone(Ramp::Snow, 0.30 + 0.35 * (v - 0.7), x, y)
                    } else {
                        tone(
                            Ramp::Water,
                            0.42 + 0.40 * v + if ray { 0.07 } else { 0.0 },
                            x,
                            y,
                        )
                    }
                }
                Some(Style::Kiln) => {
                    // A furnace sunset behind chimneys.
                    let chimney = [(6, 14), (15, 22), (46, 18), (53, 10)]
                        .iter()
                        .any(|(a, b)| (x - a).abs() < 3 && y > *b);
                    if v > 0.72 {
                        tone(Ramp::Earth, 0.22 + 0.2 * v, x, y)
                    } else if chimney {
                        tone(Ramp::Earth, 0.16, x, y)
                    } else {
                        tone(Ramp::Rust, 0.18 + 0.62 * v, x, y)
                    }
                }
                Some(Style::Choir) => {
                    // Mist among hanging stems.
                    let n = smooth(x as f32 / 9.0 + 20.0, y as f32 / 6.0 + 20.0, 9);
                    let stem = ((x as f32 + 3.0 * (v * 5.0).sin()) / 11.0).rem_euclid(1.0) < 0.13
                        && y < 14 + (noise(x / 11, 2, 3) * 18.0) as i32;
                    if stem {
                        tone(Ramp::Leaf, 0.10, x, y)
                    } else if v > 0.74 {
                        tone(Ramp::Leaf, 0.10 + 0.20 * n, x, y)
                    } else {
                        tone(Ramp::Grass, 0.16 + 0.42 * v * (0.6 + n), x, y)
                    }
                }
                None => tone(Ramp::Steel, 0.20 + 0.25 * v, x, y),
            };
            p.set(x, y, c);
        }
    }
    p
}

/// The colours of a side that stand in for the owner's.
fn livery(style: Option<Style>) -> Ramp {
    match style {
        Some(Style::Meridian) => Ramp::Teal,
        Some(Style::Kiln) => Ramp::Fire,
        Some(Style::Choir) => Ramp::Violet,
        None => Ramp::Grey,
    }
}

/// An icon showing `model` over a side's backdrop with its name.
pub fn icon(model: &Model, style: Option<Style>, name: &str) -> Picture {
    let mut p = backdrop(style);
    if let Some((lo, hi)) = model.bounds() {
        // Fit the picture's outline between the frame and the name.
        let mut b = [f32::MAX, f32::MAX, f32::MIN, f32::MIN];
        let mut trial = Lens::centred(240, 240);
        let span = (hi - lo).len().max(0.2);
        trial.zoom = 3.4 / span;
        trial.samples = 1;
        let q = trial.body(model);
        for y in 0..q.h {
            for x in 0..q.w {
                if q.get(x, y) != 0 {
                    b = [
                        b[0].min(x as f32),
                        b[1].min(y as f32),
                        b[2].max(x as f32 + 1.0),
                        b[3].max(y as f32 + 1.0),
                    ];
                }
            }
        }
        let (w, h) = (b[2] - b[0], b[3] - b[1]);
        let k = (54.0 / w).min(36.0 / h);
        let mut lens = Lens::centred(60, 48);
        lens.zoom = trial.zoom * k;
        lens.samples = 3;
        lens.ox = 30.0 - ((b[0] + b[2]) / 2.0 - 120.0) * k;
        lens.oy = 21.0 - ((b[1] + b[3]) / 2.0 - 120.0) * k;
        let body = lens.body(model);
        let shade = lens.shadow(model);
        let own = livery(style);
        for y in 0..48 {
            for x in 0..60 {
                let c = body.get(x, y);
                if (HOUSE..HOUSE + 16).contains(&c) {
                    p.set(x, y, own.at(15 - i32::from(c - HOUSE)));
                } else if c != 0 {
                    p.set(x, y, c);
                } else if shade.get(x, y) != 0 {
                    // Darken the backdrop under the shadow.
                    let o = i32::from(p.get(x, y)) - 32;
                    if o >= 0 {
                        p.set(x, y, (32 + o / 16 * 16 + (o % 16 - 3).max(0)) as u8);
                    }
                } else if [(1, 0), (-1, 0), (0, 1), (0, -1)]
                    .iter()
                    .any(|(i, j)| body.get(x + i, y + j) != 0)
                {
                    p.set(x, y, INK);
                }
            }
        }
    }
    finish(&mut p, style, name);
    p
}

/// The name strip and the frame.
fn finish(p: &mut Picture, style: Option<Style>, name: &str) {
    let edge = livery(style);
    let mut name = name.trim_start_matches("The ").to_owned();
    while tiny_width(&name) > 56 {
        name.pop();
    }
    p.fill(0, 40, 60, 8, INK);
    let x = (60 - tiny_width(&name)) / 2;
    tiny(p, x, 41, &name, WHITE);
    for i in 0..60 {
        p.set(i, 0, edge.at(11));
        p.set(i, 47, edge.at(6));
        p.set(i, 39, edge.at(8));
    }
    for i in 0..48 {
        p.set(0, i, edge.at(11));
        p.set(59, i, edge.at(6));
    }
}

/// An eye that sees through the mist.
fn eye() -> Picture {
    let mut p = backdrop(Some(Style::Choir));
    for y in 1..39 {
        for x in 1..59 {
            let (u, v) = (x as f32 - 29.5, y as f32 - 20.0);
            let lid = 13.0 * (1.0 - (u / 25.0).powi(2));
            let r = (u * u + v * v).sqrt();
            let c = if v.abs() < lid {
                if r < 3.6 {
                    if u > 0.0 && v < 0.0 { WHITE } else { INK }
                } else if r < 10.0 {
                    // Rays of the iris.
                    let ray = noise((v.atan2(u) * 7.0) as i32, 1, 4);
                    tone(Ramp::Violet, 0.45 + 0.3 * ray + 0.03 * r, x, y)
                } else if r < 11.2 {
                    Ramp::Violet.at(2)
                } else {
                    tone(
                        Ramp::Sand,
                        0.95 - 0.035 * (r - 11.0) - (v / lid).abs() * 0.12,
                        x,
                        y,
                    )
                }
            } else if v.abs() < lid + 2.2 {
                Ramp::Violet.at(if v < 0.0 { 11 } else { 7 })
            } else if v < 0.0
                && r < 27.0
                && (v.atan2(u) * 6.0).rem_euclid(1.0) < 0.22
                && v.abs() < lid + 8.0
            {
                Ramp::Violet.at(13)
            } else {
                continue;
            };
            p.set(x, y, c);
        }
    }
    p
}

/// The picture of a superweapon's icon.
fn power(name: &str) -> Picture {
    if name == "FarWhisper" {
        let mut p = eye();
        finish(&mut p, Some(Style::Choir), rules::name_of(name));
        return p;
    }
    let (style, anim, frame) = match name {
        "HaloStorm" => (Style::Meridian, "BOLTHIT", 2),
        "AegisDome" => (Style::Meridian, "DOMEUP", 9),
        "FurnaceRocket" => (Style::Kiln, "NUKECLD", 13),
        "SlagPlating" => (Style::Kiln, "SLAGUP", 8),
        "GrandChorus" => (Style::Choir, "CHORUS1", 14),
        _ => (Style::Choir, "CHORUS1", 14),
    };
    let mut p = backdrop(Some(style));
    let f = &fx::frames(anim)[frame];
    // Shrink the effect's opaque box into the icon.
    let used: Vec<(i32, i32)> = (0..f.w * f.h)
        .map(|i| (i % f.w, i / f.w))
        .filter(|&(x, y)| f.get(x, y) != 0)
        .collect();
    let (x0, x1) = (
        used.iter().map(|u| u.0).min().unwrap_or(0),
        used.iter().map(|u| u.0).max().unwrap_or(1),
    );
    let (y0, y1) = (
        used.iter().map(|u| u.1).min().unwrap_or(0),
        used.iter().map(|u| u.1).max().unwrap_or(1),
    );
    let k = ((x1 - x0 + 1) as f32 / 54.0).max((y1 - y0 + 1) as f32 / 37.0);
    for y in 1..39 {
        for x in 1..59 {
            let sx = (x0 + x1) as f32 / 2.0 + (x as f32 - 29.5) * k;
            let sy = (y0 + y1) as f32 / 2.0 + (y as f32 - 19.5) * k;
            let c = f.get(sx as i32, sy as i32);
            if c != 0
                && used
                    .binary_search_by_key(&(sy as i32, sx as i32), |u| (u.1, u.0))
                    .is_ok()
            {
                p.set(x, y, c);
            }
        }
    }
    finish(&mut p, Some(style), rules::name_of(name));
    p
}

/// Every icon: file name and picture.
pub fn icons() -> Vec<(String, Picture)> {
    let mut out = Vec::new();
    let side = |id: &str| SIDES.iter().find(|s| id.starts_with(s.0)).map(|s| s.2);
    for (id, s, role) in rules::side_buildings() {
        let st = rules::style_of(s);
        let mut m = role.model(st, 0.1);
        // A gun post shows its gun, which the game draws as a unit.
        let gun = match role {
            Role::Gun => Some(format!("{}TURR", SIDES[s].0)),
            Role::Flak => Some(format!("{}FLAKT", SIDES[s].0)),
            _ => None,
        };
        if let Some(g) = gun {
            let gun = units::craft(&g).whole().yaw(0.42);
            let z =
                |m: &Model, top: bool| m.bounds().map_or(0.0, |b| if top { b.1.2 } else { b.0.2 });
            m.add(&gun.at(V(0.0, 0.0, z(&m, true) - z(&gun, false) - 0.05)));
        }
        out.push((format!("{id}IC"), icon(&m, Some(st), rules::name_of(&id))));
    }
    for s in SIDES {
        let mut m = Model::new();
        let k = s.2.look();
        for i in 0..4 {
            let y = i as f32 * 0.5;
            match s.2 {
                Style::Meridian => {
                    m.cone(V(0.0, y, 0.0), V(0.0, y, 0.45), 0.13, 0.09, k.wall);
                    m.rod(V(0.0, y, 0.12), V(0.0, y + 0.5, 0.12), 0.06, k.wall);
                    m.rod(V(0.0, y, 0.30), V(0.0, y + 0.5, 0.30), 0.03, k.light);
                }
                Style::Kiln => {
                    m.slab(V(-0.1, y, 0.0), V(0.2, 0.5, 0.42), k.wall);
                    m.slab(V(-0.14, y, 0.0), V(0.28, 0.2, 0.54), k.wall);
                }
                Style::Choir => {
                    m.rod(V(0.0, y, 0.05), V(0.0, y + 0.5, 0.05), 0.09, k.wall);
                    for j in 0..3 {
                        let z = y + j as f32 * 0.17;
                        m.cone(
                            V(0.0, z, 0.0),
                            V(0.12 - 0.12 * (j % 3) as f32, z, 0.62),
                            0.07,
                            0.01,
                            k.trim,
                        );
                    }
                }
            }
        }
        let id = format!("{}WALL", s.0);
        out.push((format!("{id}IC"), icon(&m, Some(s.2), rules::name_of(&id))));
    }
    for id in infantry::IDS {
        if !id.starts_with("CV") {
            out.push((
                format!("{id}IC"),
                icon(&infantry::portrait(id), side(id), rules::name_of(id)),
            ));
        }
    }
    for id in units::IDS {
        if side(id).is_some() && rules::name_of(id) != "?" {
            // Turned to show the front and one flank.
            let m = units::craft(id).whole().yaw(0.42);
            out.push((format!("{id}IC"), icon(&m, side(id), rules::name_of(id))));
        }
    }
    for (name, file) in rules::super_icons() {
        out.push((file, power(&name)));
    }
    let mut blank = backdrop(None);
    finish(&mut blank, None, "");
    out.push(("XXICON".into(), blank));
    out
}

/// A cursor drawn from a function that gives ink at points from its middle.
fn cursor(f: impl Fn(f32, f32) -> u8) -> Picture {
    let (w, h) = (56, 44);
    let mut p = Picture::new(w, h);
    for y in 0..h {
        for x in 0..w {
            p.set(x, y, f(x as f32 - 27.5, y as f32 - 21.5));
        }
    }
    outline(&mut p);
    p
}

fn outline(p: &mut Picture) {
    let o = p.clone();
    for y in 0..p.h {
        for x in 0..p.w {
            if o.get(x, y) == 0 && (-1..=1).any(|i| (-1..=1).any(|j| o.get(x + i, y + j) != 0)) {
                p.set(x, y, INK);
            }
        }
    }
}

/// An arrowhead pointing along `a` whose tip is `r` from the middle.
fn dart(x: f32, y: f32, a: f32, r: f32, long: f32) -> bool {
    let (u, v) = (x * a.cos() + y * a.sin(), -x * a.sin() + y * a.cos());
    u < r && u > r - long && v.abs() < (r - u) * 0.75
}

/// The cursor file: every cursor at its fixed place.
// spec: S-0214 (the cursor frames)
pub fn cursors() -> Vec<u8> {
    let mut v = vec![Picture::new(56, 44); 512];
    // The arrow points from its hot spot at the corner.
    let mut arrow = Picture::new(56, 44);
    for y in 0..20 {
        for x in 0..14 {
            let (fx, fy) = (x as f32, y as f32);
            let head = fx <= fy * 0.72 && fy < 14.5 - fx * 0.32;
            let tail =
                (fx - 1.2 - (fy - 8.0) * 0.52 - 1.4).abs() < 1.7 && (11.0..18.5).contains(&fy);
            if head || tail {
                arrow.set(
                    x + 1,
                    y + 1,
                    if fx < fy * 0.3 {
                        Ramp::Snow.at(12)
                    } else {
                        WHITE
                    },
                );
            }
        }
    }
    outline(&mut arrow);
    v[0] = arrow;
    let mut run = |from: usize, n: usize, f: &dyn Fn(f32, f32, f32) -> u8| {
        for i in 0..n {
            let t = i as f32 / n as f32;
            v[from + i] = cursor(|x, y| f(x, y, t));
        }
    };
    let when = |on: bool, c: u8| if on { c } else { 0 };
    // Scrolling at the edges: up, then clockwise.
    for (from, c) in [(2, WHITE), (10, RED)] {
        for k in 0..8 {
            let a = -PI / 2.0 + k as f32 * PI / 4.0;
            run(from + k, 1, &|x, y, _| {
                when(
                    dart(x, y, a, 12.0, 13.0)
                        || (dart(x, y, a, 4.0, 9.0) && !dart(x, y, a, 1.5, 9.0)),
                    c,
                )
            });
        }
    }
    // Selecting: four corners that breathe.
    run(18, 13, &|x, y, t| {
        let r = 11.0 + 2.5 * (t * TAU).cos();
        let (a, b) = (x.abs(), y.abs() * 1.25);
        when((a.max(b) - r).abs() < 1.1 && a.min(b) > r - 6.0, GREEN)
    });
    // Moving: darts closing on a point.
    let go = |c: u8| {
        move |x: f32, y: f32, t: f32| {
            let r = 13.0 - 6.0 * t;
            let near = (0..4).any(|k| {
                dart(
                    -x,
                    -y * 1.3,
                    k as f32 * PI / 2.0 + PI / 4.0,
                    -(r - 7.0),
                    6.5,
                ) && (x * x + y * y) < 260.0
            });
            when(near || x * x + y * y < 3.2, c)
        }
    };
    run(31, 10, &go(GREEN));
    let barred = |x: f32, y: f32| {
        let r = (x * x + y * y).sqrt();
        (r - 10.5).abs() < 1.6 || (r < 10.5 && (x - y).abs() < 2.0)
    };
    run(41, 1, &|x, y, _| when(barred(x, y), RED));
    // Attacking: a turning sight.
    let sight = |c: u8, close: f32| {
        move |x: f32, y: f32, t: f32| {
            let r = (x * x + y * y).sqrt();
            let a = y.atan2(x) + t * PI / 2.0;
            let gap = (a * 2.0).sin().abs() < 0.30;
            when(
                ((r - 10.0 - close * (t * TAU).sin()).abs() < 1.3 && !gap)
                    || (gap && r > 5.0 && r < 14.5)
                    || r < 1.3,
                c,
            )
        }
    };
    run(53, 5, &sight(RED, 1.0));
    run(58, 5, &sight(LAMPS + 2, 0.0));
    // Guarding: a shield.
    let shield =
        |x: f32, y: f32| y > -11.0 && y < 12.0 && x.abs() < 9.0 - (y - 1.0).max(0.0) * 0.85;
    run(68, 5, &|x, y, t| {
        when(
            shield(x, y),
            if shield(x * 1.35, y * 1.3 + 0.5) && t * 5.0 % 2.0 < 1.0 {
                0
            } else {
                BLUE
            },
        )
    });
    // Entering: darts into a doorway.
    run(89, 10, &|x, y, t| {
        let door = (x.abs() < 9.0 && y.abs() < 11.0) && !(x.abs() < 6.5 && y > -8.5);
        when(
            door || (y < 10.0 && dart(x, y - 8.0 * t + 9.0, PI / 2.0, 8.0, 7.0)),
            GREEN,
        )
    });
    run(99, 1, &|x, y, _| {
        when(
            barred(x, y) || (x.abs() < 5.0 && y.abs() < 6.0 && !(x.abs() < 3.0 && y > -4.0)),
            RED,
        )
    });
    // Deploying: a box unfolding.
    run(110, 9, &|x, y, t| {
        let k = 5.0 + 5.0 * t;
        let core = x.abs() < 4.5 && y.abs() < 4.5;
        when(
            core || (0..4).any(|q| dart(x, y, q as f32 * PI / 2.0, k + 5.0, 5.0)),
            GREEN,
        )
    });
    run(119, 1, &|x, y, _| {
        when(barred(x, y) || (x.abs() < 3.5 && y.abs() < 3.5), RED)
    });
    // Selling: a turning coin.
    let coin = |x: f32, y: f32, t: f32| {
        let q = (t * TAU).cos().abs().max(0.18);
        let r = ((x / q).powi(2) + y * y).sqrt();
        let mark = (x / q).abs() < 1.6 && y.abs() < 7.0
            || (y.abs() - 3.5).abs() < 1.2 && (x / q).abs() < 4.0;
        if r > 11.0 {
            0
        } else if r > 9.0 {
            YELLOW
        } else if mark {
            WHITE
        } else {
            LAMPS + 2
        }
    };
    run(129, 10, &coin);
    run(149, 1, &|x, y, _| {
        if barred(x, y) { RED } else { coin(x, y, 0.0) }
    });
    // Repairing: a spanner that swings.
    let spanner = |x: f32, y: f32, t: f32| {
        let a = -0.8 + 0.5 * (t * TAU).sin();
        let (u, w) = (x * a.cos() + y * a.sin(), -x * a.sin() + y * a.cos());
        let head = |c: f32| {
            ((u - c).powi(2) + w * w).sqrt() < 4.8 && !((u - c) * c.signum() > 0.5 && w.abs() < 1.9)
        };
        when(
            (u.abs() < 8.0 && w.abs() < 1.8) || head(9.0) || head(-9.0),
            14,
        )
    };
    run(150, 20, &spanner);
    run(170, 20, &|x, y, t| {
        if spanner(x, y, t) != 0 { GREEN } else { 0 }
    });
    run(190, 1, &|x, y, _| {
        if barred(x, y) {
            RED
        } else {
            spanner(x, y, 0.0)
        }
    });
    let bomb = |x: f32, y: f32, t: f32| {
        let r = (x * x + (y - 2.0).powi(2)).sqrt();
        if r < 8.0 {
            if r < 3.0 && x < 0.0 { 12 } else { 11 }
        } else if (x - 5.0).abs() < 1.5 && (-11.0..-5.0).contains(&y) {
            14
        } else {
            when(
                (x - 6.0).powi(2) + (y + 12.0).powi(2) < 6.0 + 8.0 * (t * TAU).sin().abs(),
                YELLOW,
            )
        }
    };
    run(204, 1, &bomb);
    run(309, 10, &bomb);
    run(259, 1, &|x, y, _| {
        when(
            (x * x + y * y < 120.0 && y < -2.0)
                || ((x.abs() - (4.0 - y) * 0.7).abs() < 1.0 && (-2.0..5.0).contains(&y))
                || (x.abs() < 2.0 && (4.0..11.0).contains(&y)),
            WHITE,
        )
    });
    // The superweapons, each a circle with its sign.
    let aim = |c: u8, sign: fn(f32, f32) -> bool| {
        move |x: f32, y: f32, t: f32| {
            let r = (x * x + y * y).sqrt();
            let a = (y.atan2(x) / TAU * 12.0 + t * 2.0).rem_euclid(1.0);
            when(((r - 16.5).abs() < 1.6 && a < 0.62) || sign(x, y), c)
        }
    };
    run(
        279,
        20,
        &aim(LAMPS + 8, |x, y| {
            ((x + y * 0.45 + 2.0).abs() < 2.0 && (-10.0..1.0).contains(&y))
                || ((x + y * 0.45 - 3.5).abs() < 2.0 && (-1.0..10.0).contains(&y))
                || (y.abs() < 1.2 && x.abs() < 4.0)
        }),
    );
    run(
        319,
        10,
        &aim(LAMPS + 3, |x, y| {
            dart(x, y, -PI / 2.0, 10.0, 9.0)
                || (x.abs() < 3.0 && (-3.0..6.0).contains(&y))
                || (y > 4.0 && y < 9.0 && x.abs() < 6.0 && x.abs() > 2.0)
        }),
    );
    run(
        346,
        4,
        &aim(LAMPS + 2, |x, y| {
            x.abs() < 8.0 && y.abs() < 8.0 && (x + 40.0) % 5.0 > 1.4 && (y + 40.0) % 5.0 > 1.4
        }),
    );
    run(
        357,
        4,
        &aim(BLUE, |x, y| ((x * x + y * y).sqrt() - 6.0).abs() < 1.5),
    );
    run(369, 1, &spanner);
    run(384, 1, &|x, y, _| {
        when(
            (x.abs() < 3.0 && y.abs() < 10.0) || (y.abs() < 3.0 && x.abs() < 10.0),
            GREEN,
        )
    });
    // Dragging the view.
    for k in 0..9 {
        let a = -PI / 2.0 + (k as f32 - 1.0) * PI / 4.0;
        run(385 + k, 1, &|x, y, _| {
            when(
                x * x + y * y < 14.0 || (k > 0 && dart(x, y, a, 13.0, 8.0)),
                WHITE,
            )
        });
    }
    run(404, 9, &|x, y, t| {
        let s = sight(LAMPS + 2, 1.0)(x, y, t);
        if s != 0 {
            s
        } else {
            go(GREEN)(x * 0.8, y * 0.8, t)
        }
    });
    run(
        450,
        10,
        &aim(LAMPS + 10, |x, y| {
            y < 6.0 && ((x * x + (y - 6.0).powi(2)).sqrt() - 12.0).abs() < 1.6
                || (y - 6.0).abs() < 1.3 && x.abs() < 12.0
        }),
    );
    run(460, 10, &|x, y, _| when(barred(x, y), RED));
    run(
        470,
        10,
        &aim(GREEN, |x, y| {
            (x - 5.0 * (y * 0.4).sin()).abs() < 1.6 && y.abs() < 10.0
                || (x + 5.0 * (y * 0.4).sin()).abs() < 1.6 && y.abs() < 10.0
        }),
    );
    run(480, 8, &aim(RED, |x, y| dart(x, y, -PI / 2.0, 10.0, 18.0)));
    run(
        488,
        8,
        &aim(LAMPS + 12, |x, y| {
            (0..3).any(|k| ((x * x + (y * 1.8).powi(2)).sqrt() - 3.0 - 4.0 * k as f32).abs() < 1.1)
        }),
    );
    run(
        496,
        8,
        &aim(LAMPS + 13, |x, y| {
            y.abs() < 6.0 * (1.0 - (x / 11.0).powi(2)) && x * x + y * y > 9.0
        }),
    );
    run(504, 8, &aim(WHITE, |x, y| dart(x, y, 0.0, 10.0, 18.0)));
    sprite::shp(&v)
}

/// The small marks above units.
fn pips() -> Vec<Picture> {
    let block = |c: u8, w: i32, h: i32| {
        let mut p = Picture::new(15, 13);
        let (x, y) = ((15 - w) / 2, (13 - h) / 2);
        p.fill(x, y, w, h, INK);
        p.fill(x, y, w - 1, h - 1, c);
        p
    };
    let person = |c: u8| {
        let mut p = Picture::new(15, 13);
        p.fill(6, 4, 3, 2, c);
        p.fill(5, 6, 5, 3, c);
        p
    };
    let chevrons = |n: i32, c: u8| {
        let mut p = Picture::new(15, 13);
        for k in 0..n {
            for x in 0..9 {
                let y = 4 + k * 3 + (x - 4i32).abs() / 2;
                p.set(x + 3, y, c);
                p.set(x + 3, y + 1, c);
            }
        }
        outline(&mut p);
        p
    };
    let cross = |c: u8| {
        let mut p = Picture::new(15, 13);
        p.fill(6, 3, 3, 7, c);
        p.fill(4, 5, 7, 3, c);
        outline(&mut p);
        p
    };
    let mut v = vec![
        block(8, 5, 3),
        block(GREEN, 5, 3),
        block(YELLOW, 5, 3),
        block(WHITE, 5, 3),
        block(RED, 5, 3),
        block(BLUE, 5, 3),
        person(11),
    ];
    v[0] = block(11, 5, 3);
    v.extend([GREEN, YELLOW, WHITE, RED, BLUE, 13].map(person));
    v.push(cross(GREEN));
    v.push(chevrons(1, YELLOW));
    v.push(chevrons(2, YELLOW));
    v.extend([GREEN, YELLOW, RED].map(|c| {
        let mut p = Picture::new(15, 13);
        p.fill(7, 5, 1, 3, c);
        p
    }));
    v.push(chevrons(1, 11));
    let mut spanner = Picture::new(15, 13);
    for i in 0..7 {
        spanner.fill(4 + i, 9 - i, 2, 2, 14);
    }
    outline(&mut spanner);
    v.push(spanner);
    v
}

/// A sidebar button's frames.
fn button(w: i32, h: i32, n: usize, sign: impl Fn(f32, f32) -> bool) -> Vec<u8> {
    let v: Vec<Picture> = (0..n)
        .map(|f| {
            let mut p = Picture::new(w, h);
            // At rest, pressed, grey, lit, flashing.
            let (hi, lo, ink) = [
                (11, 6, Ramp::Snow.at(13)),
                (5, 9, LAMPS + 2),
                (5, 4, Ramp::Steel.at(6)),
                (13, 8, LAMPS + 1),
                (15, 10, LAMPS),
            ][f];
            for y in 0..h {
                for x in 0..w {
                    let edge = x == 0 || y == 0;
                    let foot = x == w - 1 || y == h - 1;
                    let v = if edge {
                        hi
                    } else if foot {
                        2
                    } else {
                        lo - 2 * y / h
                    };
                    p.set(x, y, Ramp::Steel.at(v));
                }
            }
            let push = i32::from(f == 1);
            for y in 0..h {
                for x in 0..w {
                    if sign(
                        (x - push) as f32 - (w - 1) as f32 / 2.0,
                        (y - push) as f32 - (h - 1) as f32 / 2.0,
                    ) {
                        p.set(x, y, ink);
                    }
                }
            }
            p
        })
        .collect();
    sprite::shp(&v)
}

/// The sidebar's button files.
pub fn buttons() -> Vec<(String, Vec<u8>)> {
    vec![
        (
            "SELL.SHP".into(),
            button(32, 28, 2, |x, y| {
                let r = (x * x + y * y).sqrt();
                (r < 9.5 && r > 7.5)
                    || (x.abs() < 1.1 && y.abs() < 6.0)
                    || ((y.abs() - 3.0).abs() < 1.0 && x.abs() < 3.5)
            }),
        ),
        (
            "REPAIR.SHP".into(),
            button(32, 28, 2, |x, y| {
                let (u, w) = ((x - y) * 0.7, (x + y) * 0.7);
                (u.abs() < 7.0 && w.abs() < 1.6)
                    || [8.0f32, -8.0].iter().any(|c| {
                        ((u - c).powi(2) + w * w).sqrt() < 4.2
                            && !((u - c) * c.signum() > 0.5 && w.abs() < 1.5)
                    })
            }),
        ),
        (
            "TAB00.SHP".into(),
            button(28, 27, 5, |x, y| {
                (x.abs() < 8.0 && (0.0..8.0).contains(&y) && !(x.abs() < 2.0 && y > 3.0))
                    || ((-7.0..0.0).contains(&y) && x.abs() < 9.0 + y * 1.2)
            }),
        ),
        (
            "TAB01.SHP".into(),
            button(28, 27, 5, |x, y| {
                y > -8.0
                    && y < 9.0
                    && x.abs() < 8.0 - (y - 1.0).max(0.0) * 0.9
                    && !(y > -5.0 && y < 5.0 && x.abs() < 4.5 - (y - 1.0).max(0.0) * 0.9)
            }),
        ),
        (
            "TAB02.SHP".into(),
            button(28, 27, 5, |x, y| {
                x * x + (y + 5.0).powi(2) < 11.0
                    || ((-1.0..9.0).contains(&y) && x.abs() < 5.5 && !(y > 4.0 && x.abs() < 1.2))
            }),
        ),
        (
            "TAB03.SHP".into(),
            button(28, 27, 5, |x, y| {
                ((1.0..5.0).contains(&y) && x.abs() < 9.5)
                    || ((-3.5..1.0).contains(&y) && x.abs() < 5.0)
                    || ((-3.0..-1.0).contains(&y) && x > 4.0 && x < 12.0)
                    || ((5.0..8.0).contains(&y) && x.abs() < 8.0 && (x + 20.0) % 4.0 < 2.7)
            }),
        ),
        (
            "R-UP.SHP".into(),
            button(60, 14, 3, |x, y| dart(x, y, -PI / 2.0, 4.0, 7.0)),
        ),
        (
            "R-DN.SHP".into(),
            button(60, 14, 3, |x, y| dart(x, y, PI / 2.0, 4.0, 7.0)),
        ),
    ]
}

/// The shared depth picture of buildings: a body stands on the two front
/// edges of its foundation, so what is beside it is in front of its walls.
// spec: S-0102 claim 31 and F5 (reference point, bytes), F2 (steps of depth)
fn depths() -> Vec<u8> {
    let (w, h, left, top) = (396, 520, 198, 446);
    let mut p = Picture::new(w, h);
    for y in 0..h {
        for x in 0..w {
            // The front corner is 30 rows below the reference point.
            let edge = 30 - (x - left).abs() / 2;
            let row = y - top;
            let a = edge - 30 + (edge - row).max(0) / 3 + (row - edge).clamp(0, 30 - edge);
            p.set(x, y, (65 + a).clamp(1, 190) as u8);
        }
    }
    sprite::shp(&[p])
}

/// The other interface sprites.
pub fn sprites() -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = vec![
        ("MOUSE.SHA".into(), cursors()),
        ("PIPS.SHP".into(), sprite::shp(&pips())),
        ("BUILDNGZ.SHA".into(), depths()),
    ];
    // The second pips: loads in five colours, empty places, then shots.
    let bar = |c: u8, x: i32, w: i32, h: i32| {
        let mut p = Picture::new(9, 9);
        p.fill(x, 9 - h - 2, w, h, c);
        p
    };
    let mut second: Vec<Picture> = [
        11, GREEN, YELLOW, WHITE, RED, BLUE, 8, GREEN, YELLOW, WHITE, RED, BLUE, 13,
    ]
    .iter()
    .map(|c| bar(*c, 3, 3, 4))
    .collect();
    second.push(bar(YELLOW, 3, 3, 6));
    second.push(bar(11, 3, 3, 6));
    second.extend((0..5).map(|k| bar(LAMPS + 2, 3, 3, 2 + k)));
    out.push(("PIPS2.SHP".into(), sprite::shp(&second)));
    // The frames the health bars lie in.
    let bracket = |n: i32| {
        let mut p = Picture::new(41, 7);
        let w = 2 * n + 1;
        let x = (41 - w) / 2;
        p.fill(x, 1, w, 5, INK);
        for i in 0..w {
            p.set(x + i, 1, 12);
            p.set(x + i, 5, 11);
        }
        p.set(x, 2, 12);
        p.set(x, 3, 12);
        p.set(x, 4, 12);
        p.set(x + w - 1, 2, 11);
        p.set(x + w - 1, 3, 11);
        p.set(x + w - 1, 4, 11);
        p
    };
    // spec: S-0111 claim 6 (17 segments for vehicles, 8 for infantry, two pixels apart)
    let mut small = Picture::new(41, 7);
    // The infantry's frame hangs from a point eleven pixels right.
    small.paste(&bracket(8), -9, 0);
    out.push(("PIPBRD.SHP".into(), sprite::shp(&[bracket(17), small])));
    let spin: Vec<Picture> = (0..7)
        .map(|f| {
            let a = f as f32 / 7.0 * PI;
            cursor(|x, y| {
                let (u, w) = (x * a.cos() + y * a.sin(), -x * a.sin() + y * a.cos());
                let head = |c: f32| {
                    ((u - c).powi(2) + w * w).sqrt() < 4.8
                        && !((u - c) * c.signum() > 0.5 && w.abs() < 1.9)
                };
                if (u.abs() < 8.0 && w.abs() < 1.8) || head(9.0) || head(-9.0) {
                    YELLOW
                } else {
                    0
                }
            })
        })
        .collect();
    out.push(("WRENCH.SHP".into(), sprite::shp(&spin)));
    let fuse: Vec<Picture> = (0..8)
        .map(|f| {
            cursor(|x, y| {
                let r = (x * x + (y - 2.0).powi(2)).sqrt();
                if r < 6.0 {
                    11
                } else if (x - 3.0).abs() < 1.2 && (-9.0..-3.0).contains(&y) {
                    14
                } else if (x - 3.0).powi(2) + (y + 10.0).powi(2)
                    < if f % 2 == 0 { 9.0 } else { 3.0 }
                {
                    YELLOW
                } else {
                    0
                }
            })
        })
        .collect();
    out.push(("BOMBCURS.SHP".into(), sprite::shp(&fuse)));
    // Candidate cells of a placement: 0 good, 2 bad, 3 out of reach.
    let cell = |c: u8, k: i32| {
        let mut p = Picture::new(60, 30);
        for y in 0..30 {
            for x in 0..60 {
                let d = (x as f32 - 29.5).abs() / 30.0 + (y as f32 - 14.5).abs() / 15.0;
                if d <= 1.0 && (d > 0.90 || (x + y * 2) % k == 0) {
                    p.set(x, y, c);
                }
            }
        }
        p
    };
    out.push((
        "PLACE.SHP".into(),
        sprite::shp(&[
            cell(GREEN, 4),
            cell(YELLOW, 4),
            cell(RED, 4),
            cell(YELLOW, 6),
        ]),
    ));
    // The clock over an icon: what is still to come lies dark.
    let clock: Vec<Picture> = (0..56)
        .map(|f| {
            let done = f as f32 / 55.0;
            let mut p = Picture::new(60, 48);
            for y in 0..48 {
                for x in 0..60 {
                    let a = (x as f32 - 29.5).atan2(23.5 - y as f32).rem_euclid(TAU) / TAU;
                    if a > done && (x + y) % 2 == 0 {
                        p.set(x, y, INK);
                    }
                }
            }
            p
        })
        .collect();
    out.push(("GCLOCK2.SHP".into(), sprite::shp(&clock)));
    let mut dark = Picture::new(60, 48);
    dark.fill(0, 0, 60, 48, INK);
    out.push(("DARKEN.SHP".into(), sprite::shp(&[dark])));
    // A soldier's shadow, frame 1.
    let mut spot = Picture::new(24, 14);
    for y in 0..14 {
        for x in 0..24 {
            if ((x as f32 - 11.5) / 8.0).powi(2) + ((y as f32 - 6.5) / 4.0).powi(2) < 1.0 {
                spot.set(x, y, 1);
            }
        }
    }
    out.push((
        "INFSHDW.SHP".into(),
        sprite::shp(&[Picture::new(24, 14), spot]),
    ));
    out.push(("OREGATH.SHP".into(), gather()));
    out
}

/// Ore drawn up into a harvester: eight directions of fifteen steps.
// spec: S-0402 claim 5a (the harvesting sprite's frames)
fn gather() -> Vec<u8> {
    let lens = Lens::centred(120, 110);
    let v: Vec<Picture> = (0..8)
        .flat_map(|row| {
            // Rows run counter-clockwise from the last direction.
            let q = 7 - row;
            (0..15).map(move |f| (q, f))
        })
        .map(|(q, f)| {
            let a = q as f32 * PI / 4.0 - 0.75 * PI;
            let mut m = Model::new();
            for i in 0..16 {
                let t = (f as f32 / 15.0 + i as f32 / 16.0).fract();
                let side = (noise(i, 1, 5) - 0.5) * 0.8 * (1.0 - t);
                let at = V(0.95 - 0.45 * t, side, 0.06 + 0.45 * t * (1.6 - t)).yaw(a);
                let k = 0.045 * (1.2 - t);
                m.ball(
                    at,
                    V(k, k, k),
                    if i % 3 == 0 {
                        mat(0.98, 0.85, 0.45)
                    } else {
                        mat(0.85, 0.60, 0.18)
                    },
                );
            }
            lens.body(&m)
        })
        .collect();
    sprite::shp(&v)
}
