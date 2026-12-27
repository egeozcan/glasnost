//! The whole pack: every file, sorted into the archives of a game folder.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use glasnost_fmt::idx::{IdxSound, IdxWriter};
use glasnost_fmt::mix::{MixWriter, WriteLayout, id_hash};
use glasnost_fmt::wav::ima_wav;

use crate::buildings::{Civil, limb};
use crate::palette::Grade;
use crate::rules::{CIVILS, SIDES};
use crate::solid::{Lens, Model, Picture, V, glow, mat, noise};
use crate::terrain::Theater;
use crate::{
    audio, cameo, font, fx, infantry, maps, palette, panel, rules, speech, sprite, terrain, text,
    units,
};

/// One file of the pack: its archive, its name and its bytes.
type Item = (String, String, Vec<u8>);
/// Work that makes some files.
type Job = Box<dyn Fn() -> Vec<Item> + Send + Sync>;

/// The archives of a folder by name, each with its files.
pub type Archives = BTreeMap<String, Vec<(String, Vec<u8>)>>;

const PHASES: usize = 12;
/// Places where a damaged building is broken open.
const HURT: usize = 2;

fn building_lens(size: (i32, i32)) -> Lens {
    let n = size.0 + size.1;
    let mut l = Lens::centred(n * 30 + 260, n * 30 + 220);
    // spec: S-0108 (the canvas centre is the foundation's top corner)
    l.oy = (l.h / 2) as f32;
    l
}

/// The part of a picture that changes over `views`, frame by frame.
fn moving(views: &[Picture]) -> Vec<Picture> {
    let (w, h) = (views[0].w, views[0].h);
    let mut on = vec![false; (w * h) as usize];
    for v in &views[1..] {
        for y in 0..h {
            for x in 0..w {
                on[(y * w + x) as usize] |= v.get(x, y) != views[0].get(x, y);
            }
        }
    }
    views
        .iter()
        .map(|v| {
            let mut p = Picture::new(w, h);
            for y in 0..h {
                for x in 0..w {
                    if on[(y * w + x) as usize] {
                        p.set(x, y, v.get(x, y));
                    }
                }
            }
            p
        })
        .collect()
}

/// `whole` without what moves: where a moving part leaves its place, the
/// still picture must not show it.
fn still(whole: &Picture, parts: &[Picture], views: &[Picture]) -> Picture {
    let mut p = whole.clone();
    for (i, c) in p.px.iter_mut().enumerate() {
        let moves = parts.iter().any(|v| v.px[i] != 0);
        if moves && views.iter().any(|v| v.px[i] == 0) {
            *c = 0;
        }
    }
    p
}

/// Whether any picture shows anything.
fn shows(v: &[Picture]) -> bool {
    v.iter()
        .any(|p| (0..p.h).any(|y| (0..p.w).any(|x| p.get(x, y) != 0)))
}

/// What rises from a building at time `t` of its working loop, in one of the
/// two layers of [`fx::plume`].
fn breath(lens: &Lens, m: &Model, t: f32, seed: i32, side: &str, veil: bool) -> Picture {
    let mut view = Picture::new(lens.w, lens.h);
    for (k, &(at, strength)) in m.vents.iter().enumerate() {
        fx::plume(
            &mut view,
            lens.spot(at),
            strength,
            t,
            seed + k as i32,
            side,
            veil,
        );
    }
    view
}

/// A side's buildings as they look at work, on their shadows.
///
/// Each is a list of layers with the game's code of how far one sees through
/// them.
pub fn working(side: usize, t: f32) -> Vec<Vec<(Picture, u8)>> {
    let (code, _, st, _) = SIDES[side];
    rules::ROLES
        .iter()
        .map(|(r, _)| {
            let lens = Lens::centred(320, 260);
            let mut p = lens.shadow(&r.model(st, 0.0));
            let m = r.model(st, t);
            p.paste(&lens.body(&m), 0, 0);
            vec![
                (p, 0),
                (breath(&lens, &m, t, 7, code, true), 2),
                (breath(&lens, &m, t, 7, code, false), 1),
            ]
        })
        .collect()
}

/// What a side's buildings break into: heaps lie where the breaks let the
/// upper works down, with beams on end in them.
fn heap(m: &mut Model, at: V, r: f32, seed: i32, side: &str) {
    let (plate, stone, beam) = match side {
        "ME" => (
            mat(0.42, 0.45, 0.48),
            mat(0.30, 0.31, 0.32),
            mat(0.52, 0.54, 0.55),
        ),
        "KI" => (
            mat(0.25, 0.24, 0.23),
            mat(0.42, 0.24, 0.16),
            mat(0.36, 0.22, 0.15),
        ),
        _ => (
            mat(0.18, 0.31, 0.28),
            mat(0.25, 0.24, 0.20),
            mat(0.56, 0.43, 0.21),
        ),
    };
    let n = (18.0 * r) as i32 + 5;
    for i in 0..n {
        let q = |j: i32| noise(i, j, seed);
        let far = q(1).sqrt();
        let a = q(2) * std::f32::consts::TAU;
        let z = 0.55 * r * (1.0 - far) * q(3);
        let p = at + V(a.cos() * far * r, a.sin() * far * r, z);
        let s = r * (0.20 + 0.22 * q(4));
        let shade = 0.65 + 0.55 * q(5);
        if q(6) < 0.62 {
            m.boulder(p, V(s, s, s * 0.8), seed + i, stone.dim(shade));
        } else {
            // A sheet that lies askew.
            let (x, y) = (V(1.0, 0.0, 0.0).yaw(a), V(0.0, 1.0, 0.0).yaw(a));
            let x = V(x.0, x.1, 0.8 * (q(7) - 0.5)).unit();
            m.block(
                (p, p + x.cross(y).unit().times(0.03)),
                (x, y),
                (s * 1.5, s),
                (s * 1.5, s),
                plate.dim(shade),
            );
        }
    }
    for i in 0..3 {
        let q = |j: i32| noise(i, j, seed + 40);
        let a = q(1) * std::f32::consts::TAU;
        let foot = at + V(a.cos(), a.sin(), 0.0).times(0.5 * r);
        let lean = V(0.9 * (q(2) - 0.5), 0.9 * (q(3) - 0.5), 0.35 + 0.8 * q(4));
        m.rod(foot, foot + lean.times(1.5 * r), 0.024, beam);
    }
    m.ball(at, V(r * 0.5, r * 0.5, r * 0.18), glow(1.0, 0.38, 0.08));
    // What ran in its veins comes out: sparks of light, slag, or sap.
    let blood = match side {
        "ME" => glow(0.35, 1.0, 0.95),
        "KI" => glow(1.0, 0.55, 0.12),
        _ => glow(0.45, 1.0, 0.30),
    };
    for i in 0..5 {
        let q = |j: i32| noise(i, j, seed + 60);
        let a = q(1) * std::f32::consts::TAU;
        let p = at + V(a.cos(), a.sin(), 0.0).times(r * (0.45 + 0.6 * q(2)));
        let s = 0.022 + 0.05 * q(3);
        let flat = if side == "ME" { 0.8 } else { 0.35 };
        m.ball(
            p + V(0.0, 0.0, 0.10 * r),
            V(s * 1.6, s * 1.3, s * flat),
            blood,
        );
    }
}

/// The frame that shows where walls and roofs are gone, about the points
/// where they were hit.
fn frame(m: &mut Model, hits: &[V], seed: i32, side: &str) {
    let mut out = Model::new();
    for (i, c) in hits.iter().enumerate().take(3) {
        let q = |j: i32| noise(i as i32, j, seed + 90);
        let (tall, wide) = (
            (c.2 * (0.72 + 0.30 * q(1))).clamp(0.26, 0.86),
            0.20 + 0.10 * q(2),
        );
        let turn = if q(3) > 0.5 { 0.0 } else { 1.5708 };
        let foot = |s: f32| V(c.0, c.1, 0.0) + V(wide * s, 0.0, 0.0).yaw(turn);
        let up = |z: f32| V(0.0, 0.0, z);
        match side {
            "KI" => {
                // Posts with a beam that hangs from one of them.
                let iron = mat(0.46, 0.37, 0.32).metal(0.4);
                let short = tall * (0.50 + 0.4 * q(4));
                out.rod(foot(-1.0), foot(-1.0) + up(tall), 0.046, iron);
                out.rod(foot(1.0), foot(1.0) + up(short), 0.046, iron);
                out.rod(
                    foot(-1.1) + up(tall * 0.92),
                    foot(1.0) + up(short * 0.92),
                    0.040,
                    iron,
                );
            }
            _ => {
                // Bent ribs that no longer meet.
                let tone = if side == "ME" {
                    mat(0.80, 0.84, 0.86).metal(0.4)
                } else {
                    mat(0.72, 0.55, 0.26).metal(0.7)
                };
                for (s, z) in [(-1.0, tall), (1.0, tall * (0.55 + 0.35 * q(5)))] {
                    let bow = V(0.5 * wide * s, 0.0, 0.0).yaw(turn);
                    limb(
                        &mut out,
                        &[
                            foot(1.2 * s),
                            foot(1.2 * s) + bow.times(0.35) + up(0.45 * z),
                            foot(1.2 * s) + up(0.80 * z),
                            foot(1.2 * s) - bow.times(0.9) + up(z),
                        ],
                        0.052,
                        0.034,
                        tone,
                    );
                }
            }
        }
    }
    m.bare(&out);
}

/// Broken pieces around the foot of a building; `k` is how much is lost.
fn rubble(m: &mut Model, size: (i32, i32), k: f32, seed: i32, side: &str) {
    let (w, h) = (size.0 as f32, size.1 as f32);
    let n = (k * 9.0 * (w + h)) as i32;
    for i in 0..n {
        let q = |j: i32| noise(i, j, seed);
        // Along the two sides that face the viewer.
        let at = if q(1) > 0.5 {
            V(w - 0.06 - 0.30 * q(2), h * q(3), 0.0)
        } else {
            V(w * q(3), h - 0.06 - 0.30 * q(2), 0.0)
        };
        // Round halls stand in a round litter, and none lies in a strict row.
        let (cx, cy) = (w / 2.0, h / 2.0);
        let at = if side == "ME" || side == "VC" || i % 3 == 0 {
            let a = -0.6 + 2.8 * q(3);
            let far = 0.86 - 0.26 * q(2) * q(2);
            V(cx + cx * far * a.cos(), cy + cy * far * a.sin(), 0.0)
        } else {
            at
        };
        let r = 0.035 + 0.075 * q(4);
        let shade = 0.65 + 0.45 * q(5);
        let own = |r: f32, g: f32, b: f32| mat(r * shade, g * shade, b * shade);
        let block = |w: f32, h: f32, stuff| {
            Model::new()
                .taper(
                    V(-r * w, -r, 0.0),
                    V(2.0 * r * w, 2.0 * r, r * h),
                    [r * 0.7 * q(7), r * 0.7 * q(8), r * 0.5, r * 0.3],
                    stuff,
                )
                .yaw(q(9) * 3.0)
        };
        // Each side breaks into what it was built of.
        let lump = match side {
            // Grey plate in thin shards, and radome.
            "ME" if q(6) > 0.30 => block(1.5, 0.9, own(0.46, 0.49, 0.51)),
            "ME" => block(0.9, 1.8, own(0.22, 0.28, 0.34)),
            // Bricks, and girders lying across them.
            "KI" if q(6) > 0.22 => block(0.9, 1.0, own(0.42, 0.24, 0.16)),
            "KI" => {
                let mut bar = Model::new();
                bar.rod(
                    V(-3.2 * r, 0.0, 0.03),
                    V(3.2 * r, 0.0, 0.03 + r),
                    0.022,
                    mat(0.22, 0.21, 0.21),
                );
                bar.yaw(q(9) * 3.0)
            }
            // Torn green plate, bent brass and acid run out on the ground.
            "VC" => {
                let mut rag = Model::new();
                if q(6) > 0.55 {
                    rag.taper(
                        V(-1.5 * r, -r, 0.0),
                        V(3.0 * r, 2.0 * r, 0.6 * r),
                        [r * q(7), r * q(8), r * 0.5, r * 0.3],
                        own(0.18, 0.31, 0.28),
                    );
                } else if q(6) > 0.28 {
                    rag.rod(
                        V(0.0, 0.0, 0.0),
                        V(2.2 * r, 0.0, 1.8 * r),
                        0.32 * r,
                        own(0.56, 0.43, 0.21),
                    );
                } else {
                    rag.ball(
                        V(0.0, 0.0, 0.0),
                        V(1.7 * r, 1.4 * r, 0.02),
                        glow(0.45, 1.0, 0.30),
                    );
                }
                rag.yaw(q(9) * 3.0)
            }
            _ => block(1.0, 0.8 + 1.4 * q(6), own(0.50, 0.47, 0.43)),
        };
        m.add(&lump.at(at));
    }
}

fn seed_of(name: &str) -> i32 {
    name.bytes().fold(7, |h, b| h * 5 % 9973 + i32::from(b))
}

/// The same view at half the size, quick to draw, to try things out on.
fn rough(lens: &Lens) -> Lens {
    Lens {
        w: lens.w / 2,
        h: lens.h / 2,
        ox: lens.ox / 2.0,
        oy: lens.oy / 2.0,
        zoom: lens.zoom / 2.0,
        samples: 1,
        ..*lens
    }
}

/// A building with the share `k` of it broken away.
fn broken(lens: &Lens, model: &Model, post: bool, k: f32, seed: i32) -> Model {
    let small = rough(lens);
    let whole = small.body(model);
    broken_with(&small, model, &whole, None, post, k, seed).0
}

/// Core of [`broken`]: takes the already-roughened `small` lens and its
/// pre-rendered `whole` (plus optional `quarter_whole` at `rough(small)`), and
/// returns both the broken model and its `small.body` picture so callers do not
/// re-render the same model.
fn broken_with(
    small: &Lens,
    model: &Model,
    whole: &Picture,
    quarter_whole: Option<&Picture>,
    post: bool,
    k: f32,
    seed: i32,
) -> (Model, Picture) {
    // The first breaks are the same however much is lost. Hits are added
    // or left out until the loss shows and yet the building is still known.
    let area = |p: &Picture| p.px.iter().filter(|c| **c != 0).count() as f32;
    let peak = |p: &Picture| p.px.iter().position(|c| *c != 0).unwrap_or(0) as i32 / p.w;
    let whole_area = area(whole);
    let whole_peak = peak(whole);
    let mid = small.h / 2;
    let mut n = if k > 0.6 { 2 * HURT } else { HURT };
    let least = if k > 0.6 { HURT + 1 } else { 1 };
    let mut more = true;
    // Nearly gone must not be mistaken for merely hurt.
    let before = (k > 0.6).then(|| {
        let q_lens = rough(small);
        let owned;
        let q_whole = match quarter_whole {
            Some(p) => p,
            None => {
                owned = q_lens.body(model);
                &owned
            }
        };
        let (before_m, _) = broken_with(&q_lens, model, q_whole, None, post, 0.54, seed);
        let pic = small.body(&before_m);
        let pic_area = area(&pic);
        (pic, pic_area)
    });
    let eval = |n: usize| {
        let mut m = model.clone();
        small.wound(&mut m, n, seed);
        let left = small.body(&m);
        (n, m, left)
    };
    let mut prev: Option<(usize, Model, Picture)> = None;
    let mut curr = eval(n);
    for _ in 0..20 {
        if curr.0 != n {
            if let Some(hit) = prev.as_mut().filter(|e| e.0 == n) {
                std::mem::swap(&mut curr, hit);
            } else {
                drop(prev.take());
                let next = eval(n);
                prev = Some(std::mem::replace(&mut curr, next));
            }
        }
        let left = &curr.2;
        let low = (mid - peak(left)) as f32 / (mid - whole_peak).max(1) as f32;
        // The share of the picture that no longer looks as it did.
        let lost = left.px.iter().zip(&whole.px).filter(|(a, b)| a != b);
        let lost = lost.count() as f32 / whole_area;
        let kept = area(left) / whole_area;
        let same = before.as_ref().is_some_and(|(b, b_area)| {
            let new = left.px.iter().zip(&b.px).filter(|(a, b)| a != b).count();
            (new as f32) < 0.29 * *b_area
        });
        let (over, under) = if k > 0.6 {
            (
                kept < 0.66
                    || !same
                        && (low < if post { 0.40 } else { 0.55 }
                            || kept < if post { 0.60 } else { 0.72 }
                            || lost > if post { 0.66 } else { 0.58 }),
                (same && kept > 0.70)
                    || lost < if post { 0.46 } else { 0.32 }
                    || (post && kept > 0.84),
            )
        } else if post {
            (lost > 0.44, lost < 0.26)
        } else {
            (lost > 0.36, lost < 0.17)
        };
        if over && n > least {
            n -= 1;
            more = false;
        } else if more && under {
            // Too little shows.
            n += 1;
        } else {
            break;
        }
    }
    (curr.1, curr.2)
}

/// The seed and both broken models that suit a building best. Hurt it keeps
/// the most of itself, and nearly gone it looks the least like that.
fn breaks(lens: &Lens, model: &Model, size: (i32, i32), name: &str) -> (i32, [Model; 2]) {
    let post = size.0 * size.1 == 1;
    let count = |p: &Picture| p.px.iter().filter(|c| **c != 0).count() as f32;
    let small = rough(lens);
    let whole_pic = small.body(model);
    let quarter_whole = rough(&small).body(model);
    let whole = count(&whole_pic);
    let worth = |seed: i32| {
        let (hurt_model, hurt) = broken_with(&small, model, &whole_pic, None, post, 0.54, seed);
        let (gone_model, gone) = broken_with(
            &small,
            model,
            &whole_pic,
            Some(&quarter_whole),
            post,
            0.68,
            seed,
        );
        let new = hurt.px.iter().zip(&gone.px).filter(|(a, b)| a != b).count();
        let kept = (count(&hurt) / whole).min(0.94);
        let score = kept + 1.2 * (new as f32 / whole).min(0.35);
        (score, seed, [hurt_model, gone_model])
    };
    let first = seed_of(name);
    let mut best = worth(first);
    for i in 1..4 {
        let candidate = worth(first + 31 * i);
        if candidate.0 > best.0 {
            best = candidate;
        }
    }
    (best.1, best.2)
}

/// Draw the two degrees of damage, reusing the winning models unless a
/// lighting change could alter the picture used to choose the breaks.
fn damage(lens: &Lens, model: &Model, size: (i32, i32), name: &str) -> (i32, [[Picture; 2]; 2]) {
    let (seed, [hurt, gone]) = breaks(lens, model, size, name);
    let leak = match &name[..2] {
        "ME" => Some([0.35, 1.0, 0.95]),
        "VC" => Some([0.45, 1.0, 0.30]),
        _ => None,
    };
    let pictures = [(0.54, hurt), (0.68, gone)].map(|(k, selected)| {
        // Its windows go dark, most of them once it is nearly gone.
        let dark = model.doused_if_changed(if k > 0.6 { 0.85 } else { 0.55 }, seed);
        let m = if dark.is_none() && model.leak == leak {
            selected
        } else {
            drop(selected);
            let mut dark = dark.unwrap_or_else(|| model.clone());
            dark.leak = leak;
            broken(lens, &dark, size.0 * size.1 == 1, k, seed)
        };
        wreck(lens, m, size, k, seed, name)
    });
    (seed, pictures)
}

/// A building of which the share `k` is lost, among its own rubble.
fn wreck(
    lens: &Lens,
    mut m: Model,
    size: (i32, i32),
    k: f32,
    seed: i32,
    name: &str,
) -> [Picture; 2] {
    let mut shadow = lens.shadow(&m);
    let bare = lens.body(&m);
    // No shadow of what no longer hangs there.
    let mut both = shadow.clone();
    both.paste(&bare, 0, 0);
    for (x, y) in both.loose() {
        shadow.set(x, y, 0);
    }
    // A harbour's debris sinks.
    if !name.ends_with("DOCK") {
        rubble(&mut m, size, k, seed, &name[..2]);
        let (w, h) = (size.0 as f32, size.1 as f32);
        // Every fourth break is the middle of a hit.
        let mut hits: Vec<V> = m.breaks().iter().step_by(4).map(|b| b.0).collect();
        // What has nothing to lose above the ground is hit on the ground.
        for i in hits.len() as i32..if k > 0.6 { 5 } else { 1 } {
            let q = |j: i32| noise(i, j, seed + 3);
            hits.push(V(w * q(1), h * q(2), 0.0));
        }
        let struck: Vec<V> = m.breaks().iter().step_by(4).map(|b| b.0).collect();
        let small = (w.min(h) / 2.0).min(1.0);
        for (i, c) in hits.iter().enumerate() {
            let i = i as i32;
            let r = small * (0.26 + 0.16 * noise(i, 1, seed)) * if k > 0.6 { 1.25 } else { 1.0 };
            let out = 0.30 * small + 0.35 * noise(i, 2, seed);
            let at = V(
                (c.0 + out).clamp(r, (w - r).max(r)),
                (c.1 + out).clamp(r, (h - r).max(r)),
                0.05,
            );
            heap(&mut m, at, r, seed + i * 7, &name[..2]);
        }
        if k > 0.6 && size.0 * size.1 > 1 && !name.ends_with("PADS") {
            frame(&mut m, &struck, seed, &name[..2]);
        }
    } else if k > 0.6 {
        // But its ribs still stand out of the water.
        let struck: Vec<V> = m.breaks().iter().step_by(4).map(|b| b.0).collect();
        frame(&mut m, &struck, seed, &name[..2]);
    }
    let mut body = lens.body(&m);
    // What lost its hold has fallen.
    for (x, y) in bare.loose() {
        if body.get(x, y) == bare.get(x, y) {
            body.set(x, y, 0);
        }
    }
    // Even when nearly gone, some walls and paint show what it was.
    // Hurt, it is still clean; nearly gone, it is black with soot.
    [
        body.scorched(if k > 0.6 { 0.34 } else { 0.20 }, seed),
        shadow,
    ]
}

/// Every building of a side, damaged and nearly destroyed, for a contact
/// sheet.
pub fn wrecks(side: usize) -> Vec<Picture> {
    let (code, _, st, _) = SIDES[side];
    let lens = Lens::centred(320, 260);
    std::thread::scope(|scope| {
        let hands: Vec<_> = rules::ROLES
            .iter()
            .map(|(r, suffix)| {
                let lens = &lens;
                scope.spawn(move || {
                    let model = r.model(st, 0.0);
                    let name = format!("{code}{suffix}");
                    let (_, views) = damage(lens, &model, r.size(), &name);
                    views.map(|[body, mut p]| {
                        p.paste(&body, 0, 0);
                        p
                    })
                })
            })
            .collect();
        let mut out = Vec::new();
        for h in hands {
            out.extend(h.join().expect("a building"));
        }
        out
    })
}

/// A building's sprites: itself, its moving parts, and its rising.
fn building(
    name: &str,
    size: (i32, i32),
    buildup: bool,
    model: impl Fn(f32) -> Model,
) -> Vec<Item> {
    let lens = building_lens(size);
    let at_rest = model(0.0);
    let whole = lens.body(&at_rest);
    let (seed, [[hurt, hurt_shadow], [gone, gone_shadow]]) = damage(&lens, &at_rest, size, name);
    let shadow = lens.shadow(&at_rest);
    let ar = |n: String, b: Vec<u8>| ("conquer.mix".to_owned(), n, b);
    let mut views = Vec::with_capacity(PHASES);
    views.push(whole);
    views.extend((1..PHASES).map(|i| lens.body(&model(i as f32 / PHASES as f32))));
    let parts = moving(&views);
    let whole = still(&views[0], &parts, &views);
    let sprite = sprite::shp_shadowed(
        vec![whole.clone(), hurt, whole, gone],
        vec![shadow.clone(), hurt_shadow, shadow, gone_shadow],
    );
    let mut out = vec![ar(format!("{name}.SHP"), sprite)];
    // What moves on it stands where it stands.
    let foot = (0..lens.h)
        .rev()
        .find(|&y| (0..lens.w).any(|x| views[0].get(x, y) != 0))
        .unwrap_or(0);
    if shows(&parts) {
        out.push(ar(format!("{name}A.SHP"), sprite::shp_from(&parts, foot)));
    } else {
        // A still building keeps an empty sprite for its setting.
        out.push(ar(
            format!("{name}A.SHP"),
            sprite::shp(&[Picture::new(8, 8)]),
        ));
    }
    // The smoke is seen through, so it has sprites of its own.
    let layers = |f: &dyn Fn(bool) -> Vec<Picture>, end: &str, out: &mut Vec<Item>| {
        for (k, veil) in [("B", false), ("C", true)] {
            let v = f(veil);
            let v = if shows(&v) {
                v
            } else {
                vec![Picture::new(8, 8)]
            };
            out.push(ar(
                format!("{name}{k}{end}.SHP"),
                sprite::shp_from(&v, foot),
            ));
        }
    };
    // Its lamps and fires light the ground.
    let mid = V(size.0 as f32 / 2.0, size.1 as f32 / 2.0, 0.0);
    out.push(ar(
        format!("{name}GL.SHP"),
        sprite::shp(&[at_rest.pool(mid)]),
    ));
    if buildup {
        let smoke = |veil| {
            (0..PHASES)
                .map(|i| {
                    let t = i as f32 / PHASES as f32;
                    breath(&lens, &model(t), t, seed, &name[..2], veil)
                })
                .collect()
        };
        layers(&smoke, "", &mut out);
        // Damaged, its machines stand still and it burns.
        let at = lens.wound(&mut at_rest.clone(), HURT, seed);
        let blaze = fx::blaze((lens.w, lens.h), &at, PHASES, seed);
        out.push(ar(format!("{name}AD.SHP"), sprite::shp_from(&blaze, foot)));
        let reek = |veil| fx::reek((lens.w, lens.h), &at, PHASES, seed, veil);
        layers(&reek, "D", &mut out);
        const N: usize = 20;
        let top = at_rest.bounds().map_or(1.0, |b| b.1.2);
        let up: Vec<Model> = (0..N)
            .map(|i| {
                let t = (i + 1) as f32 / N as f32;
                at_rest.at(V(0.0, 0.0, -top * (1.0 - t).powf(1.4)))
            })
            .collect();
        out.push(ar(
            format!("{name}MK.SHP"),
            sprite::shp_shadowed(
                up.iter().map(|m| lens.body(m)).collect(),
                up.iter().map(|m| lens.shadow(m)).collect(),
            ),
        ));
    }
    out
}

fn jobs() -> Vec<Job> {
    let mut v: Vec<Job> = Vec::new();
    let mut add = |f: Box<dyn Fn() -> Vec<Item> + Send + Sync>| v.push(f);
    let to = |a: &'static str| move |(n, b): (String, Vec<u8>)| (a.to_owned(), n, b);

    // The settings and texts.
    add(Box::new(move || {
        let l = |n: &str, t: String| ("local.mix".to_owned(), n.to_owned(), t.into_bytes());
        let mut out = vec![
            l("rulesmd.ini", rules::rules_ini()),
            l("rules.ini", rules::rules_ini()),
            l("artmd.ini", rules::art_ini()),
            l("art.ini", rules::art_ini()),
            l("soundmd.ini", text::sound_ini()),
            l("sound.ini", text::sound_ini()),
            l("evamd.ini", text::news_ini()),
            l("eva.ini", text::news_ini()),
            l("thememd.ini", text::theme_ini()),
            l("theme.ini", text::theme_ini()),
            l("mpmodesmd.ini", rules::modes_ini()),
            l("mpmodes.ini", rules::modes_ini()),
            l("fpbattle.ini", "; The rules as they are.\n[General]\n".into()),
            l("fpfree.ini", "[MultiplayerDialogSettings]\nAlliesAllowed=no\nAllyChangeAllowed=no\n".into()),
            l("aimd.ini", "; The engine brings its own opponents.\n[TaskForces]\n[ScriptTypes]\n[TeamTypes]\n[AITriggerTypes]\n".into()),
            l("ai.ini", "; The engine brings its own opponents.\n[TaskForces]\n[ScriptTypes]\n[TeamTypes]\n[AITriggerTypes]\n".into()),
        ];
        for a in ["langmd.mix", "language.mix"] {
            out.push((a.into(), "ra2md.csf".into(), text::strings()));
            out.push((a.into(), "ra2.csf".into(), text::strings()));
        }
        out
    }));

    // Palettes and the lighting table.
    add(Box::new(move || {
        let plain = || palette::file(Grade([1.0; 3]));
        let mut out: Vec<Item> = [
            "PALETTE.PAL",
            "MOUSEPAL.PAL",
            "ANIM.PAL",
            "SIDEBAR.PAL",
            "LIBMD.PAL",
        ]
        .iter()
        .map(|n| ("cache.mix".to_owned(), (*n).to_owned(), plain()))
        .collect();
        for (th, e, c) in THEATER_NAMES {
            out.push(("cache.mix".into(), format!("UNIT{e}.PAL"), plain()));
            out.push((
                "cache.mix".into(),
                format!("ISO{e}.PAL"),
                palette::file(th.grade()),
            ));
            out.push(("cache.mix".into(), format!("{c}.PAL"), plain()));
        }
        out.push((
            "cache.mix".into(),
            "VOXELS.VPL".into(),
            palette::lighting_table(),
        ));
        out.push(("cache.mix".into(), "GAME.FNT".into(), font::file()));
        out.push((
            "cache.mix".into(),
            "CAMEO.PAL".into(),
            cameo::palette_file(),
        ));
        out
    }));

    // Interface art.
    add(Box::new(move || {
        panel::sprites().into_iter().map(to("cache.mix")).collect()
    }));
    add(Box::new(move || {
        let mut out = Vec::new();
        for a in ["sidec01.mix", "sidec02.mix"] {
            for (n, b) in panel::buttons() {
                out.push((a.to_owned(), n, b));
            }
        }
        out
    }));
    add(Box::new(move || {
        cameo::gallery()
            .icons
            .iter()
            .map(|(n, p)| {
                (
                    "cameo.mix".to_owned(),
                    format!("{n}.SHP"),
                    sprite::shp(std::slice::from_ref(p)),
                )
            })
            .collect()
    }));

    // Effects.
    add(Box::new(move || {
        fx::animations()
            .into_iter()
            .map(to("conquer.mix"))
            .collect()
    }));
    add(Box::new(move || {
        let mut out: Vec<Item> = fx::projectiles()
            .into_iter()
            .map(to("conquer.mix"))
            .collect();
        for (n, k) in [("CRATE", 0), ("CRATEW", 1), ("CRATES", 2)] {
            out.push((
                "conquer.mix".into(),
                format!("{n}.SHP"),
                terrain::crate_box(k),
            ));
        }
        out.push((
            "conquer.mix".into(),
            "SHROUD.SHP".into(),
            terrain::shroud(false),
        ));
        out.push((
            "conquer.mix".into(),
            "FOG.SHP".into(),
            terrain::shroud(true),
        ));
        out
    }));

    // Buildings.
    for (name, side, role) in rules::side_buildings() {
        add(Box::new(move || {
            let st = rules::style_of(side);
            // The guns turn as voxels of their own.
            building(&name, role.size(), true, |t| role.model(st, t))
        }));
    }
    for (c, name) in CIVILS {
        add(Box::new(move || {
            let c: Civil = c;
            building(name, c.size(), false, |t| c.model(t))
        }));
    }
    for s in SIDES {
        add(Box::new(move || {
            let w = terrain::wall(s.2);
            vec![
                ("conquer.mix".into(), format!("WALL{}.SHP", s.0), w.clone()),
                ("conquer.mix".into(), format!("{}WALL.SHP", s.0), w),
            ]
        }));
    }

    // Units.
    for id in infantry::IDS {
        add(Box::new(move || {
            vec![(
                "conquer.mix".into(),
                format!("{id}.SHP"),
                infantry::sprite(id),
            )]
        }));
    }
    for id in units::IDS {
        add(Box::new(move || {
            units::craft(id)
                .files()
                .into_iter()
                .flat_map(|(end, vxl, hva)| {
                    [
                        ("local.mix".to_owned(), format!("{id}{end}.VXL"), vxl),
                        ("local.mix".to_owned(), format!("{id}{end}.HVA"), hva),
                    ]
                })
                .collect()
        }));
    }

    // Theaters.
    for (th, _, c) in THEATER_NAMES {
        // spec: S-0005 claim 14 (a theater's archives)
        let archive = format!("{}.mix", c.to_lowercase());
        let a = archive.clone();
        add(Box::new(move || {
            let mut out: Vec<Item> = terrain::tiles(th, maps::banks_ref(th))
                .into_iter()
                .map(|(n, b)| (a.clone(), n, b))
                .collect();
            let s = th.suffix();
            for i in 1..=4 {
                let (n, k) = (1 + (i - 1) / 2, i);
                out.push((
                    a.clone(),
                    format!("CRATER{i}.{s}"),
                    terrain::smudge(th, n, false, k),
                ));
                out.push((
                    a.clone(),
                    format!("SCORCH{i}.{s}"),
                    terrain::smudge(th, n, true, k),
                ));
            }
            out
        }));
        add(Box::new(move || {
            terrain::objects(th)
                .into_iter()
                .map(|(n, b)| (archive.clone(), n, b))
                .collect()
        }));
    }
    add(Box::new(move || {
        THEATERS_INI
            .iter()
            .zip(THEATER_NAMES)
            .map(|(n, (th, _, _))| {
                let banks = maps::banks_ref(th);
                let slopes = banks.iter().filter(|b| b.0 != [0; 4]).count();
                (
                    "local.mix".to_owned(),
                    (*n).to_owned(),
                    terrain::theater_ini((slopes, banks.len() - slopes)).into_bytes(),
                )
            })
            .collect()
    }));
    add(Box::new(move || {
        terrain::resources()
            .into_iter()
            .map(to("conquer.mix"))
            .collect()
    }));

    // Maps.
    for p in maps::MAPS {
        add(Box::new(move || {
            vec![(
                "multimd.mix".into(),
                format!("{}.map", p.file),
                p.field().text(),
            )]
        }));
    }

    // spec: S-0701 claims 26 and 34 (announcements are individual WAVs,
    // looked up by the client's voice set, outside the effects bank)
    for (_, prefix, who) in text::ANNOUNCERS {
        for i in 0..text::NEWS.len() {
            add(Box::new(move || {
                vec![(
                    "local.mix".into(),
                    format!("{prefix}{i:02}.wav"),
                    ima_wav(&speech::announcement(who, i), 512).0,
                )]
            }));
        }
    }

    // Music.
    for (i, t) in text::TUNES.iter().enumerate() {
        add(Box::new(move || {
            vec![(
                "thememd.mix".into(),
                format!("{}.wav", t.0),
                ima_wav(&audio::tune(i), 1024).0,
            )]
        }));
    }
    v
}

/// The theaters with the letters of their palettes and the names of their
/// archives.
const THEATER_NAMES: [(Theater, &str, &str); 6] = [
    (Theater::Temperate, "TEM", "TEMPERAT"),
    (Theater::Snow, "SNO", "SNOW"),
    (Theater::Urban, "URB", "URBAN"),
    (Theater::Desert, "DES", "DESERT"),
    (Theater::NewUrban, "UBN", "URBANN"),
    (Theater::Lunar, "LUN", "LUNAR"),
];

const THEATERS_INI: [&str; 6] = [
    "TEMPERATMD.INI",
    "SNOWMD.INI",
    "URBANMD.INI",
    "DESERTMD.INI",
    "URBANNMD.INI",
    "LUNARMD.INI",
];

/// Unit responses and sound effects in the bank's two files.
fn bank() -> (Vec<u8>, Vec<u8>) {
    type Clip = Box<dyn Fn() -> glasnost_fmt::pcm::Pcm + Send + Sync>;
    let mut all: Vec<(String, Clip)> = Vec::new();
    for s in audio::SOUNDS {
        for i in 0..s.takes {
            all.push((audio::file(s.name, i), Box::new(move || s.take(i))));
        }
    }
    for r in text::responses() {
        for i in 0..r.lines.len() {
            all.push((r.file(i), Box::new(move || r.take(i))));
        }
    }
    let mut sounds = spread(all.len(), |i| IdxSound {
        name: all[i].0.clone(),
        pcm: (all[i].1)(),
        encoding: glasnost_fmt::idx::IdxEncoding::Ima,
    });
    sounds.sort_by(|a, b| a.name.cmp(&b.name));
    IdxWriter { sounds }.write()
}

/// Runs `n` pieces of work on all cores and gives the results in order.
fn spread<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let (next, done) = (AtomicUsize::new(0), Mutex::new(Vec::new()));
    let cores = std::thread::available_parallelism().map_or(2, usize::from);
    std::thread::scope(|s| {
        for _ in 0..cores {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    if i >= n {
                        return;
                    }
                    let r = f(i);
                    done.lock()
                        .expect("no worker fails holding the lock")
                        .push((i, r));
                }
            });
        }
    });
    let mut v = done.into_inner().expect("the workers are done");
    v.sort_by_key(|e| e.0);
    v.into_iter().map(|e| e.1).collect()
}

/// Makes every file of the pack.
pub fn build() -> Archives {
    let jobs = jobs();
    let mut out: Archives = BTreeMap::new();
    for items in spread(jobs.len(), |i| jobs[i]()) {
        for (archive, name, bytes) in items {
            out.entry(archive).or_default().push((name, bytes));
        }
    }
    let (idx, bag) = bank();
    let audio = out.entry("audiomd.mix".into()).or_default();
    audio.push(("audio.idx".into(), idx));
    audio.push(("audio.bag".into(), bag));
    // Archives a game folder must have, though nothing here needs them.
    // spec: S-0005 claim 16 (required archives)
    for a in ["conqmd.mix", "cameomd.mix", "mapsmd03.mix", "movmd03.mix"] {
        out.entry(a.into())
            .or_default()
            .push(("filler.ini".into(), b"; Nothing here.\n".to_vec()));
    }
    out
}

/// The bytes of an archive.
pub fn mix(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut files: Vec<(u32, Vec<u8>)> =
        files.iter().map(|(n, b)| (id_hash(n), b.clone())).collect();
    files.sort_by_key(|f| f.0 as i32);
    MixWriter {
        layout: WriteLayout::Plain,
        files,
    }
    .write()
}

/// The archives that lie loose in the folder; the rest go inside the main
/// archive.
fn loose(name: &str) -> bool {
    [
        "langmd.mix",
        "language.mix",
        "mapsmd03.mix",
        "multimd.mix",
        "thememd.mix",
        "movmd03.mix",
    ]
    .contains(&name)
}

/// Writes the pack into a folder. Gives each file's name and size.
pub fn write(dir: &Path) -> std::io::Result<Vec<(String, usize)>> {
    save(&build(), dir)
}

/// Writes what [`build`] made into a folder.
pub fn save(all: &Archives, dir: &Path) -> std::io::Result<Vec<(String, usize)>> {
    std::fs::create_dir_all(dir)?;
    let mut inner: Vec<(String, Vec<u8>)> = Vec::new();
    let mut out = Vec::new();
    let mut save = |name: &str, bytes: Vec<u8>| {
        out.push((name.to_owned(), bytes.len()));
        std::fs::write(dir.join(name), bytes)
    };
    for (name, files) in all {
        let bytes = mix(files);
        if loose(name) {
            save(name, bytes)?;
        } else {
            inner.push((name.clone(), bytes));
        }
    }
    save("ra2md.mix", mix(&inner))?;
    save(
        "ra2.mix",
        mix(&[("filler.ini".to_owned(), b"; Nothing here.\n".to_vec())]),
    )?;
    save(
        "README.txt",
        b"This folder was made by the Glasnost free pack generator (crates/freepack).\r\n\
          Everything in it is original work under GPL-3.0-or-later; it holds no file\r\n\
          of any commercial game.\r\n"
            .to_vec(),
    )?;
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reference_broken(lens: &Lens, model: &Model, post: bool, k: f32, seed: i32) -> Model {
        let lens = &rough(lens);
        let area = |p: &Picture| p.px.iter().filter(|c| **c != 0).count() as f32;
        let whole = lens.body(model);
        let peak = |p: &Picture| p.px.iter().position(|c| *c != 0).unwrap_or(0) as i32 / p.w;
        let mid = lens.h / 2;
        let mut n = if k > 0.6 { 2 * HURT } else { HURT };
        let least = if k > 0.6 { HURT + 1 } else { 1 };
        let mut m = model.clone();
        let mut more = true;
        let before = (k > 0.6).then(|| lens.body(&reference_broken(lens, model, post, 0.54, seed)));
        for _ in 0..20 {
            m = model.clone();
            lens.wound(&mut m, n, seed);
            let left = lens.body(&m);
            let low = (mid - peak(&left)) as f32 / (mid - peak(&whole)).max(1) as f32;
            let lost = left.px.iter().zip(&whole.px).filter(|(a, b)| a != b);
            let lost = lost.count() as f32 / area(&whole);
            let kept = area(&left) / area(&whole);
            let same = before.as_ref().is_some_and(|b| {
                let new = left.px.iter().zip(&b.px).filter(|(a, b)| a != b).count();
                (new as f32) < 0.29 * area(b)
            });
            let (over, under) = if k > 0.6 {
                (
                    kept < 0.66
                        || !same
                            && (low < if post { 0.40 } else { 0.55 }
                                || kept < if post { 0.60 } else { 0.72 }
                                || lost > if post { 0.66 } else { 0.58 }),
                    (same && kept > 0.70)
                        || lost < if post { 0.46 } else { 0.32 }
                        || (post && kept > 0.84),
                )
            } else if post {
                (lost > 0.44, lost < 0.26)
            } else {
                (lost > 0.36, lost < 0.17)
            };
            if over && n > least {
                n -= 1;
                more = false;
            } else if more && under {
                n += 1;
            } else {
                break;
            }
        }
        m
    }

    fn reference_breaks(lens: &Lens, model: &Model, size: (i32, i32), name: &str) -> i32 {
        let post = size.0 * size.1 == 1;
        let count = |p: &Picture| p.px.iter().filter(|c| **c != 0).count() as f32;
        let small = &rough(lens);
        let whole = count(&small.body(model));
        let worth = |seed: i32| {
            let hurt = small.body(&reference_broken(lens, model, post, 0.54, seed));
            let gone = small.body(&reference_broken(lens, model, post, 0.68, seed));
            let new = hurt.px.iter().zip(&gone.px).filter(|(a, b)| a != b).count();
            let kept = (count(&hurt) / whole).min(0.94);
            kept + 1.2 * (new as f32 / whole).min(0.35)
        };
        let mut best = (f32::MIN, 0);
        for seed in (0..4).map(|i| seed_of(name) + 31 * i) {
            let w = worth(seed);
            if w > best.0 {
                best = (w, seed);
            }
        }
        best.1
    }

    fn synthetic_building(size: (i32, i32)) -> Model {
        let mut m = Model::new();
        let (w, h) = (size.0 as f32, size.1 as f32);
        m.slab(
            V(0.1, 0.1, 0.0),
            V(w - 0.2, h - 0.2, 0.95),
            mat(0.55, 0.58, 0.62),
        );
        m.taper(
            V(0.18, 0.18, 0.95),
            V(w - 0.36, h - 0.36, 0.45),
            [0.14; 4],
            mat(0.35, 0.42, 0.52),
        );
        m.cone(
            V(w * 0.65, h * 0.35, 0.95),
            V(w * 0.65, h * 0.35, 1.75),
            0.18,
            0.10,
            mat(0.65, 0.60, 0.54),
        );
        m.ball(
            V(w * 0.35, h * 0.65, 1.35),
            V(0.24, 0.24, 0.22),
            mat(0.40, 0.52, 0.64),
        );
        m
    }

    #[test]
    fn damage_selection_matches_uncached_reference() {
        for (name, size) in [("MESYNTH", (2, 2)), ("MEPOST", (1, 1))] {
            let post = size.0 * size.1 == 1;
            let model = synthetic_building(size);
            let lens = Lens::centred(160, 140);
            let small = rough(&lens);
            let whole = small.body(&model);
            let quarter_whole = rough(&small).body(&model);

            let (opt_seed, selected) = breaks(&lens, &model, size, name);
            let ref_seed = reference_breaks(&lens, &model, size, name);
            assert_eq!(opt_seed, ref_seed, "seed mismatch for {name}");

            for seed in [opt_seed, opt_seed + 7, opt_seed + 31] {
                for (i, k) in [0.54, 0.68].into_iter().enumerate() {
                    let opt_m = broken(&lens, &model, post, k, seed);
                    let ref_m = reference_broken(&lens, &model, post, k, seed);
                    if seed == opt_seed {
                        assert_eq!(selected[i].breaks(), ref_m.breaks());
                        assert_eq!(lens.body(&selected[i]), lens.body(&ref_m));
                    }
                    assert_eq!(
                        opt_m.breaks(),
                        ref_m.breaks(),
                        "breaks mismatch for {name} k={k} seed={seed}"
                    );

                    let opt_small = small.body(&opt_m);
                    let ref_small = small.body(&ref_m);
                    assert_eq!(
                        opt_small.px, ref_small.px,
                        "rough picture mismatch for {name} k={k} seed={seed}"
                    );

                    let (with_m, with_pic) = broken_with(
                        &small,
                        &model,
                        &whole,
                        (k > 0.6).then_some(&quarter_whole),
                        post,
                        k,
                        seed,
                    );
                    assert_eq!(with_m.breaks(), ref_m.breaks());
                    assert_eq!(with_pic.px, ref_small.px);

                    let opt_full = lens.body(&opt_m);
                    let ref_full = lens.body(&ref_m);
                    assert_eq!(
                        opt_full.px, ref_full.px,
                        "full picture mismatch for {name} k={k} seed={seed}"
                    );
                }
            }
        }
    }

    #[test]
    fn wrecks_match_fresh_search_with_and_without_lighting_changes() {
        let size = (1, 1);
        let lens = Lens::centred(120, 110);
        let mut model = synthetic_building(size);
        for name in ["CIVIL", "MEPOST", "KILAMP"] {
            if name == "KILAMP" {
                for i in 0..8 {
                    model.ball(
                        V(0.15 + i as f32 * 0.1, 0.61, 1.21),
                        V(0.05, 0.05, 0.05),
                        glow(1.0, 0.8, 0.45),
                    );
                }
            }
            let (seed, pictures) = damage(&lens, &model, size, name);
            for (k, actual) in [0.54, 0.68].into_iter().zip(pictures) {
                let mut dark = model.doused(if k > 0.6 { 0.85 } else { 0.55 }, seed);
                assert_eq!(model.lamps() != dark.lamps(), name == "KILAMP");
                dark.leak = (name == "MEPOST").then_some([0.35, 1.0, 0.95]);
                let fresh = reference_broken(&lens, &dark, true, k, seed);
                assert_eq!(actual, wreck(&lens, fresh, size, k, seed, name));
            }
        }
    }
}
