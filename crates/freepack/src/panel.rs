//! Icons, cursors, pips and the other small interface art.

use std::f32::consts::{PI, TAU};

use crate::palette::{self, LAMPS, Ramp};
use crate::solid::{Lens, Model, Picture, V, mat, noise};
use crate::sprite;

// The interface colours of the master palette.
const GREEN: u8 = 3;
const YELLOW: u8 = 4;
const RED: u8 = 5;
const BLUE: u8 = 6;
const INK: u8 = 2;
const WHITE: u8 = 15;

/// A cursor drawn from a function that gives ink at points from its middle.
fn cursor(f: impl Fn(f32, f32) -> u8) -> Picture {
    let (w, h) = (56, 44);
    let mut p = Picture::new(w, h);
    for y in 0..h {
        for x in 0..w {
            p.set(x, y, f(x as f32 - 27.5, y as f32 - 21.5));
        }
    }
    p = emboss(&p);
    outline(&mut p);
    p
}

fn outline(p: &mut Picture) {
    let o = p.clone();
    for y in 0..p.h {
        for x in 0..p.w {
            if o.get(x, y) != 0 {
                continue;
            }
            // A plate casts a shadow down to the right; elsewhere its own
            // edge turns away from the light.
            if o.get(x - 1, y - 1) != 0 {
                p.set(x, y, INK);
            } else if let Some(c) = [(1, 0), (0, 1), (-1, 0), (0, -1)]
                .into_iter()
                .map(|(i, j)| o.get(x + i, y + j))
                .find(|c| *c != 0)
            {
                let c = palette::master()[usize::from(c)];
                p.set(x, y, palette::any(c.map(|v| v * 0.30)));
            }
        }
    }
}

/// Gives a flat sign the look of a small piece of painted metal: bevelled
/// edges, lit from the upper left, with a glint on the bevel.
pub fn emboss(p: &Picture) -> Picture {
    const DEEP: f32 = 3.2;
    let on = |x: i32, y: i32| !matches!(p.get(x, y), 0 | INK);
    let height = |x: i32, y: i32| {
        if !on(x, y) {
            return 0.0;
        }
        let near = (-3..=3).flat_map(|j| (-3..=3).map(move |i| (i, j)));
        near.filter(|&(i, j)| !on(x + i, y + j))
            .map(|(i, j)| ((i * i + j * j) as f32).sqrt())
            .fold(DEEP, f32::min)
    };
    let mut out = p.clone();
    let light = V(-0.52, -0.66, 0.54);
    for y in 0..p.h {
        for x in 0..p.w {
            if !on(x, y) {
                continue;
            }
            let n = V(
                height(x - 1, y) - height(x + 1, y),
                height(x, y - 1) - height(x, y + 1),
                1.9,
            )
            .unit();
            let k = n.dot(light);
            let shine = ((k - 0.80) / 0.20).max(0.0).powi(2);
            let tone = 0.34 + 0.86 * k;
            let c = palette::master()[usize::from(p.get(x, y))];
            let c = c.map(|v| (v * tone + 0.75 * shine).min(1.0));
            out.set(x, y, palette::any(c));
        }
    }
    out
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
    arrow = emboss(&arrow);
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
    // A charge: three sticks in a strap under a clock whose light blinks.
    let bomb = |x: f32, y: f32, t: f32| {
        if x * x + (y - 1.0).powi(2) < 14.0 {
            let hand = (x.abs() < 0.8 && (-2.0..1.5).contains(&y))
                || (y.abs() < 1.6 && y > 0.2 && (0.0..2.5).contains(&x));
            if hand { 11 } else { WHITE }
        } else if x * x + (y - 1.0).powi(2) < 24.0 {
            11
        } else if (x - 7.0).powi(2) + (y + 11.0).powi(2) < 2.0 + 7.0 * (t * TAU).sin().abs() {
            YELLOW
        } else if x.abs() < 10.0 && (-8.0..11.0).contains(&y) {
            if (y - 1.0).abs() < 2.4 {
                12
            } else if (x.abs() - 3.3).abs() < 0.6 {
                11
            } else {
                RED
            }
        } else {
            when((x - 7.0).abs() < 0.9 && (-11.0..-8.0).contains(&y), 14)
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
        &aim(LAMPS + 6, |x, y| {
            (0..3).any(|k| ((x * x + (y * 1.8).powi(2)).sqrt() - 3.0 - 4.0 * k as f32).abs() < 1.1)
        }),
    );
    run(
        496,
        8,
        &aim(LAMPS + 7, |x, y| {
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
            let mut mark = Picture::new(w, h);
            let push = i32::from(f == 1);
            for y in 0..h {
                for x in 0..w {
                    if sign(
                        (x - push) as f32 - (w - 1) as f32 / 2.0,
                        (y - push) as f32 - (h - 1) as f32 / 2.0,
                    ) {
                        mark.set(x, y, ink);
                    }
                }
            }
            // The sign stands out of the plate and throws a shadow on it.
            for y in 0..h {
                for x in 0..w {
                    if mark.get(x, y) != 0 {
                        p.set(x + 1, y + 1, Ramp::Steel.at(1));
                    }
                }
            }
            p.paste(&emboss(&mark), 0, 0);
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
            // Facing 0 is map north (−y), one eighth-turn clockwise
            // from straight up on the screen. The lens projects it.
            let a = q as f32 * PI / 4.0 - PI / 2.0;
            // The brushes, teeth and nozzle meet the ground about 0.82
            // cells forward. F8 already moves the canvas towards them.
            let intake = 0.82 - 30.0 / 256.0;
            let mut m = Model::new();
            for i in 0..16 {
                let t = (f as f32 / 15.0 + i as f32 / 16.0).fract();
                let left = 1.0 - t;
                let side = (noise(i, 1, 5) - 0.5) * 0.85 * left;
                // A few bright chips kick up above the far side of the
                // hull. Both arcs flatten out as they reach the intake.
                let kick = if i % 3 == 0 { 2.05 } else { 0.25 };
                let height = 0.03 + 0.05 * t + kick * t * left * left;
                let at = V(intake + 0.46 * left, side, height).yaw(a);
                let k = 0.050 - 0.030 * t;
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
