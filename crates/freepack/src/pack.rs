//! The whole pack: every file, sorted into the archives of a game folder.

use std::collections::BTreeMap;
use std::io::{BufWriter, Write};
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use glasnost_fmt::idx::{IdxSound, IdxWriter};
use glasnost_fmt::mix::{IndexOrder, MixWriter, WriteLayout, id_hash};
use glasnost_fmt::wav::ima_wav;

use crate::buildings::{Civil, Role, Style, limb};
use crate::buildup;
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

/// Filename of the presentation-only HD companion archive written alongside
/// the standard archives.
pub const HD_ARCHIVE: &str = "glasnost-hd.mix";
/// Integer texel density of the Free Pack's HD companion archive.
pub const HD_SCALE: i32 = 2;
const HD_MANIFEST: &[u8] =
    br#"{"version":1,"sprite_scale":2,"voxel_scale":2,"tile_scale":2,"icon_scale":2}"#;

/// Draw the two degrees of damage, reusing the winning models unless a
/// lighting change could alter the picture used to choose the breaks.
fn damage(lens: &Lens, model: &Model, size: (i32, i32), name: &str) -> (i32, [[Picture; 2]; 2]) {
    let (seed, models) = damage_models(lens, model, size, name);
    let pictures = models.map(|(k, m)| wreck(lens, m, size, k, seed, name));
    (seed, pictures)
}

/// Computes the two damaged models (hurt and nearly gone) once so both 1× and
/// HD renders share the exact same damage geometry and seed.
fn damage_models(
    lens: &Lens,
    model: &Model,
    size: (i32, i32),
    name: &str,
) -> (i32, [(f32, Model); 2]) {
    let (seed, [hurt, gone]) = breaks(lens, model, size, name);
    let leak = match &name[..2] {
        "ME" => Some([0.35, 1.0, 0.95]),
        "VC" => Some([0.45, 1.0, 0.30]),
        _ => None,
    };
    let models = [(0.54, hurt), (0.68, gone)].map(|(k, selected)| {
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
        (k, m)
    });
    (seed, models)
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

/// A building's sprites: itself, its moving parts, and its multi-step
/// construction animation.
/// When `hd_scale > 1`, also renders matching `hd_scale`× sprites for
/// [`HD_ARCHIVE`] from the exact same damage seed and models.
fn building(
    name: &str,
    size: (i32, i32),
    buildup_kind: Option<(Style, Role)>,
    hd_scale: i32,
    occupied: Option<Model>,
    model: impl Fn(f32) -> Model,
) -> Vec<Item> {
    let lens = building_lens(size);
    let at_rest = model(0.0);
    let whole = lens.body(&at_rest);
    let (seed, dmg_models) = damage_models(&lens, &at_rest, size, name);
    let [hurt, hurt_shadow] = wreck(
        &lens,
        dmg_models[0].1.clone(),
        size,
        dmg_models[0].0,
        seed,
        name,
    );
    let shadow = lens.shadow(&at_rest);
    let ar = |n: String, b: Vec<u8>| ("conquer.mix".to_owned(), n, b);
    let mut views = Vec::with_capacity(PHASES);
    views.push(whole);
    views.extend((1..PHASES).map(|i| lens.body(&model(i as f32 / PHASES as f32))));
    let parts = moving(&views);
    let whole = still(&views[0], &parts, &views);
    let occ_hurt_model = occupied
        .as_ref()
        .map(|m| broken(&lens, m, size.0 * size.1 == 1, 0.54, seed));
    // spec: S-0108 claim 2 (occupiable body frames: 2·[occupied] + [hurt])
    let sprite = if let (Some(occ_model), Some(occ_hurt_m)) =
        (occupied.as_ref(), occ_hurt_model.as_ref())
    {
        let occ_whole = lens.body(occ_model);
        let occ_shadow = lens.shadow(occ_model);
        let [occ_hurt, occ_hurt_shadow] = wreck(&lens, occ_hurt_m.clone(), size, 0.54, seed, name);
        sprite::shp_shadowed(
            vec![whole, hurt, occ_whole, occ_hurt],
            vec![shadow, hurt_shadow, occ_shadow, occ_hurt_shadow],
        )
    } else {
        let [gone, gone_shadow] = wreck(
            &lens,
            dmg_models[1].1.clone(),
            size,
            dmg_models[1].0,
            seed,
            name,
        );
        sprite::shp_shadowed(
            vec![whole.clone(), hurt, whole, gone],
            vec![shadow.clone(), hurt_shadow, shadow, gone_shadow],
        )
    };
    let mut out = vec![ar(format!("{name}.SHP"), sprite)];
    // What moves on it stands where it stands.
    let foot = (0..lens.h)
        .rev()
        .find(|&y| (0..lens.w).any(|x| views[0].get(x, y) != 0))
        .unwrap_or(0);
    let has_moving = shows(&parts);
    if has_moving {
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
    let up_models: Vec<Model> = if let Some((style, role)) = buildup_kind {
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
        let up = buildup::frames(style, role);
        out.push(ar(
            format!("{name}MK.SHP"),
            sprite::shp_shadowed(
                up.iter().map(|m| lens.body(m)).collect(),
                up.iter().map(|m| lens.shadow(m)).collect(),
            ),
        ));
        up
    } else {
        Vec::new()
    };
    if hd_scale > 1 {
        let hlens = lens.scaled(hd_scale);
        let hd = |n: String, b: Vec<u8>| (HD_ARCHIVE.to_owned(), n, b);
        let [(k0, m0), (k1, m1)] = dmg_models;
        let [hhurt, hhurt_shadow] = wreck(&hlens, m0, size, k0, seed, name);
        let hshadow = hlens.shadow(&at_rest);
        let hviews: Vec<Picture> = (0..PHASES)
            .map(|i| hlens.body(&model(i as f32 / PHASES as f32)))
            .collect();
        let hparts = moving(&hviews);
        let hwhole = still(&hviews[0], &hparts, &hviews);
        let hsprite = if let (Some(occ_model), Some(occ_hurt_m)) = (occupied, occ_hurt_model) {
            let hocc_whole = hlens.body(&occ_model);
            let hocc_shadow = hlens.shadow(&occ_model);
            let [hocc_hurt, hocc_hurt_shadow] = wreck(&hlens, occ_hurt_m, size, 0.54, seed, name);
            sprite::shp_shadowed_scaled(
                vec![hwhole, hhurt, hocc_whole, hocc_hurt],
                vec![hshadow, hhurt_shadow, hocc_shadow, hocc_hurt_shadow],
                hd_scale,
            )
        } else {
            let [hgone, hgone_shadow] = wreck(&hlens, m1, size, k1, seed, name);
            sprite::shp_shadowed_scaled(
                vec![hwhole.clone(), hhurt, hwhole, hgone],
                vec![hshadow.clone(), hhurt_shadow, hshadow, hgone_shadow],
                hd_scale,
            )
        };
        out.push(hd(format!("{name}.SHP"), hsprite));
        if has_moving && shows(&hparts) {
            let hfoot = (foot * hd_scale + hd_scale - 1).min(hlens.h - 1);
            out.push(hd(
                format!("{name}A.SHP"),
                sprite::shp_from_scaled(&hparts, hfoot, hd_scale),
            ));
        }
        if buildup_kind.is_some() && !up_models.is_empty() {
            out.push(hd(
                format!("{name}MK.SHP"),
                sprite::shp_shadowed_scaled(
                    up_models.iter().map(|m| hlens.body(m)).collect(),
                    up_models.iter().map(|m| hlens.shadow(m)).collect(),
                    hd_scale,
                ),
            ));
        }
    }
    out
}

fn jobs(hd_scale: i32) -> Vec<Job> {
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
        let mut out: Vec<Item> = cameo::gallery()
            .icons
            .iter()
            .map(|(n, p)| {
                (
                    "cameo.mix".to_owned(),
                    format!("{n}.SHP"),
                    sprite::shp(std::slice::from_ref(p)),
                )
            })
            .collect();
        if hd_scale > 1 {
            out.push((
                HD_ARCHIVE.to_owned(),
                "HD.JSON".to_owned(),
                HD_MANIFEST.to_vec(),
            ));
            for (n, png) in cameo::hd_icons(hd_scale) {
                out.push((HD_ARCHIVE.to_owned(), n, png));
            }
        }
        out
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
            if hd_scale > 1 {
                out.push((
                    HD_ARCHIVE.into(),
                    format!("{n}.SHP"),
                    terrain::crate_box_scaled(k, hd_scale),
                ));
            }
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
            building(&name, role.size(), Some((st, role)), hd_scale, None, |t| {
                role.model(st, t)
            })
        }));
    }
    for (c, name) in CIVILS {
        add(Box::new(move || {
            let c: Civil = c;
            let occ = c.occupiable().then(|| c.garrisoned_model());
            building(name, c.size(), None, hd_scale, occ, |t| c.model(t))
        }));
    }
    for s in SIDES {
        add(Box::new(move || {
            let w = terrain::wall(s.2);
            let mut out = vec![
                ("conquer.mix".into(), format!("WALL{}.SHP", s.0), w.clone()),
                ("conquer.mix".into(), format!("{}WALL.SHP", s.0), w),
            ];
            if hd_scale > 1 {
                let hw = terrain::wall_scaled(s.2, hd_scale);
                out.push((HD_ARCHIVE.into(), format!("WALL{}.SHP", s.0), hw.clone()));
                out.push((HD_ARCHIVE.into(), format!("{}WALL.SHP", s.0), hw));
            }
            out
        }));
    }

    // Units.
    for id in infantry::IDS {
        add(Box::new(move || {
            let mut out = vec![(
                "conquer.mix".into(),
                format!("{id}.SHP"),
                infantry::sprite(id),
            )];
            if hd_scale > 1 {
                out.push((
                    HD_ARCHIVE.into(),
                    format!("{id}.SHP"),
                    infantry::sprite_scaled(id, hd_scale),
                ));
            }
            out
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
            let (base_tiles, hd_tiles) = terrain::tiles_pair(th, maps::banks_ref(th), hd_scale);
            let mut out: Vec<Item> = base_tiles
                .into_iter()
                .map(|(n, b)| (a.clone(), n, b))
                .collect();
            for (n, b) in hd_tiles {
                out.push((HD_ARCHIVE.to_owned(), n, b));
            }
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
                if hd_scale > 1 {
                    out.push((
                        HD_ARCHIVE.to_owned(),
                        format!("CRATER{i}.{s}"),
                        terrain::smudge_scaled(th, n, false, k, hd_scale),
                    ));
                    out.push((
                        HD_ARCHIVE.to_owned(),
                        format!("SCORCH{i}.{s}"),
                        terrain::smudge_scaled(th, n, true, k, hd_scale),
                    ));
                }
            }
            out
        }));
        add(Box::new(move || {
            let mut out: Vec<Item> = terrain::objects(th)
                .into_iter()
                .map(|(n, b)| (archive.clone(), n, b))
                .collect();
            if hd_scale > 1 {
                for (n, b) in terrain::objects_scaled(th, hd_scale) {
                    out.push((HD_ARCHIVE.to_owned(), n, b));
                }
            }
            out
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
        let mut out: Vec<Item> = terrain::resources()
            .into_iter()
            .map(to("conquer.mix"))
            .collect();
        if hd_scale > 1 {
            for (n, b) in terrain::resources_scaled(hd_scale) {
                out.push((HD_ARCHIVE.to_owned(), n, b));
            }
        }
        out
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

/// Makes every canonical 1× file of the pack (without [`HD_ARCHIVE`]).
pub fn build() -> Archives {
    build_inner(1)
}

/// Makes every file of the pack, including the presentation-only 2× HD
/// companion archive [`HD_ARCHIVE`].
pub fn build_with_hd() -> Archives {
    build_inner(HD_SCALE)
}

fn build_inner(hd_scale: i32) -> Archives {
    let jobs = jobs(hd_scale);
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

/// Keep both the index and body in signed ID order, preserving ties.
fn mix_entries<N: AsRef<str>, T>(files: impl IntoIterator<Item = (N, T)>) -> Vec<(u32, T)> {
    let mut entries: Vec<_> = files
        .into_iter()
        .map(|(name, data)| (id_hash(name.as_ref()), data))
        .collect();
    entries.sort_by_key(|f| f.0 as i32);
    entries
}

fn mix_slices(files: &[(String, Vec<u8>)]) -> Vec<(u32, &[u8])> {
    mix_entries(files.iter().map(|(name, data)| (name, data.as_slice())))
}

/// The bytes of an archive.
pub fn mix(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let slices = mix_slices(files);
    MixWriter::write_slices_ordered(&WriteLayout::Plain, &slices, IndexOrder::AsGiven)
}

fn mix_len_usize(len: u64) -> std::io::Result<usize> {
    usize::try_from(len).map_err(|_| {
        std::io::Error::new(std::io::ErrorKind::InvalidData, "MIX archive exceeds usize")
    })
}

/// Streams an archive straight to `path` without allocating an extra full copy,
/// validating the header before opening or truncating `path` (matching
/// `std::fs::write` semantics for permissions, ownership, ACLs, and symlinks).
fn write_mix_file(path: &Path, files: &[(String, Vec<u8>)]) -> std::io::Result<usize> {
    write_mix_file_with(files, || std::fs::File::create(path).map(BufWriter::new))
}

fn write_mix_file_with<W: Write>(
    files: &[(String, Vec<u8>)],
    open: impl FnOnce() -> std::io::Result<W>,
) -> std::io::Result<usize> {
    let slices = mix_slices(files);
    let mut len = 0usize;
    MixWriter::write_slices_with(&WriteLayout::Plain, &slices, IndexOrder::AsGiven, |total| {
        len = mix_len_usize(total)?;
        open()
    })?;
    Ok(len)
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
        HD_ARCHIVE,
    ]
    .contains(&name)
}

const README_BYTES: &[u8] =
    b"This folder was made by the Glasnost free pack generator (crates/freepack).\r\n\
      Everything in it is original work under GPL-3.0-or-later; it holds no file\r\n\
      of any commercial game.\r\n";

/// Writes the pack (including [`HD_ARCHIVE`]) into a folder. Gives each
/// file's name and size.
pub fn write(dir: &Path) -> std::io::Result<Vec<(String, usize)>> {
    save_owned(build_with_hd(), dir)
}

/// Writes what [`build`] made into a folder.
pub fn save(all: &Archives, dir: &Path) -> std::io::Result<Vec<(String, usize)>> {
    std::fs::create_dir_all(dir)?;
    let mut inner: Vec<(String, Vec<u8>)> = Vec::new();
    let mut out = Vec::new();
    for (name, files) in all {
        if loose(name) {
            let len = write_mix_file(&dir.join(name), files)?;
            out.push((name.clone(), len));
        } else {
            inner.push((name.clone(), mix(files)));
        }
    }
    finish_save(&mut out, &inner, dir)?;
    Ok(out)
}

/// Consumes what [`build`] made and writes it into a folder, dropping each
/// nested file's buffer as it is copied into its archive.
pub fn save_owned(all: Archives, dir: &Path) -> std::io::Result<Vec<(String, usize)>> {
    std::fs::create_dir_all(dir)?;
    let mut inner: Vec<(String, Vec<u8>)> = Vec::new();
    let mut out = Vec::new();
    for (name, files) in all {
        if loose(&name) {
            let len = write_mix_file(&dir.join(&name), &files)?;
            out.push((name, len));
        } else {
            let writer = MixWriter {
                layout: WriteLayout::Plain,
                files: mix_entries(files),
            };
            inner.push((name, writer.into_bytes_ordered(IndexOrder::AsGiven)));
        }
    }
    finish_save(&mut out, &inner, dir)?;
    Ok(out)
}

fn finish_save(
    out: &mut Vec<(String, usize)>,
    inner: &[(String, Vec<u8>)],
    dir: &Path,
) -> std::io::Result<()> {
    let ra2md_len = write_mix_file(&dir.join("ra2md.mix"), inner)?;
    out.push(("ra2md.mix".to_owned(), ra2md_len));
    let filler = [("filler.ini".to_owned(), b"; Nothing here.\n".to_vec())];
    let ra2_len = write_mix_file(&dir.join("ra2.mix"), &filler)?;
    out.push(("ra2.mix".to_owned(), ra2_len));
    std::fs::write(dir.join("README.txt"), README_BYTES)?;
    out.push(("README.txt".to_owned(), README_BYTES.len()));
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::atomic::AtomicU64;

    use super::*;
    use glasnost_fmt::image::IndexedImage;
    use glasnost_fmt::mix::{MixArchive, MixKeys};
    use glasnost_fmt::shp::{FRAME_HEADER_LEN, HEADER_LEN, Shp, ShpWriter, WriteFrame};
    use glasnost_fmt::vxl::Vxl;

    struct TempDirGuard(PathBuf);

    impl TempDirGuard {
        fn new(label: &str) -> Self {
            static NEXT_DIR: AtomicU64 = AtomicU64::new(0);
            let pid = std::process::id();
            loop {
                let n = NEXT_DIR.fetch_add(1, Ordering::Relaxed);
                let path = std::env::temp_dir().join(format!("glasnost-pack-{label}-{pid}-{n}"));
                match std::fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                    Err(e) => panic!("create temp dir {}: {e}", path.display()),
                }
            }
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn dir_entries(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn write_mix_file_preserves_existing_file_on_validation_panic_and_open_error() {
        let dir = TempDirGuard::new("preserve");
        let path = dir.path().join("language.mix");

        // 10-byte Plain header + 12-byte entry + 5-byte payload = 27 bytes.
        let initial = [("ra2md.csf".to_owned(), b"hello".to_vec())];
        let initial_len = write_mix_file(&path, &initial).unwrap();
        assert_eq!(initial_len, 27);
        let original_bytes = std::fs::read(&path).unwrap();
        assert_eq!(original_bytes.len(), 27);

        // Exceeding 65,535 entries panics during header validation before
        // opening any file, leaving the existing archive untouched.
        let too_many = vec![("x".to_owned(), Vec::new()); 65_536];
        let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = write_mix_file(&path, &too_many);
        }));
        assert!(panicked.is_err());
        assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
        assert_eq!(dir_entries(dir.path()), vec!["language.mix"]);

        let mut opened = false;
        let helper_panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = write_mix_file_with(&too_many, || {
                opened = true;
                Ok(std::io::sink())
            });
        }));
        assert!(helper_panicked.is_err());
        assert!(!opened);

        // Deterministic open-error (`PermissionDenied`) check that passes
        // unconditionally even when tests run as a privileged user (e.g. root).
        let replacement = [("ra2md.csf".to_owned(), b"replacement-payload".to_vec())];
        let err = write_mix_file_with(&replacement, || -> std::io::Result<std::io::Sink> {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "simulated permission denied",
            ))
        })
        .unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
        assert_eq!(dir_entries(dir.path()), vec!["language.mix"]);

        // A subsequent valid write replaces the existing file cleanly.
        let replaced_len = write_mix_file(&path, &replacement).unwrap();
        assert_eq!(replaced_len, 10 + 12 + b"replacement-payload".len());
        assert_eq!(std::fs::read(&path).unwrap(), mix(&replacement));
        assert_eq!(dir_entries(dir.path()), vec!["language.mix"]);
    }

    #[cfg(unix)]
    #[test]
    fn write_mix_file_rejects_readonly_existing_file() {
        use std::os::unix::fs::PermissionsExt;

        let dir = TempDirGuard::new("readonly");
        let path = dir.path().join("language.mix");
        let initial = [("ra2md.csf".to_owned(), b"original".to_vec())];
        let replacement = [("ra2md.csf".to_owned(), b"replacement".to_vec())];

        write_mix_file(&path, &initial).unwrap();
        let original_bytes = std::fs::read(&path).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();

        // Privileged Unix users (e.g. root / CAP_DAC_OVERRIDE) can open 0444
        // files for writing. Probe without truncating so unprivileged runs
        // verify real OS PermissionDenied while root runs do not spuriously
        // fail; deterministic PermissionDenied propagation is always covered by
        // `write_mix_file_preserves_existing_file_on_validation_panic_and_open_error`.
        match std::fs::OpenOptions::new().write(true).open(&path) {
            Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => {
                let err = write_mix_file(&path, &replacement).unwrap_err();
                assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
                assert_eq!(std::fs::read(&path).unwrap(), original_bytes);
                assert_eq!(
                    std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                    0o444
                );
                assert_eq!(dir_entries(dir.path()), vec!["language.mix"]);
            }
            Ok(file) => {
                drop(file);
                let len = write_mix_file(&path, &replacement).unwrap();
                assert_eq!(len, mix(&replacement).len());
                assert_eq!(std::fs::read(&path).unwrap(), mix(&replacement));
                assert_eq!(
                    std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                    0o444
                );
                assert_eq!(dir_entries(dir.path()), vec!["language.mix"]);
            }
            Err(other) => panic!("unexpected error probing readonly file: {other}"),
        }
    }

    #[cfg(unix)]
    #[test]
    fn write_mix_file_preserves_existing_file_inode_and_mode() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};

        let dir = TempDirGuard::new("mode");
        let initial = [("ra2md.csf".to_owned(), b"original".to_vec())];
        let replacement = [("ra2md.csf".to_owned(), b"replacement-payload".to_vec())];

        for (name, mode) in [
            ("private.mix", 0o600),
            ("group-read.mix", 0o640),
            ("group-write.mix", 0o660),
        ] {
            let path = dir.path().join(name);
            write_mix_file(&path, &initial).unwrap();
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(mode)).unwrap();
            let before = std::fs::metadata(&path).unwrap();

            let len = write_mix_file(&path, &replacement).unwrap();
            assert_eq!(len, mix(&replacement).len());
            assert_eq!(std::fs::read(&path).unwrap(), mix(&replacement));
            let after = std::fs::metadata(&path).unwrap();
            assert_eq!(
                (after.dev(), after.ino()),
                (before.dev(), before.ino()),
                "inode changed for {name}; in-place write is required to preserve UID/GID/ACLs"
            );
            assert_eq!(
                after.permissions().mode() & 0o777,
                mode,
                "mode mismatch for {name}"
            );
        }
        assert_eq!(
            dir_entries(dir.path()),
            vec!["group-read.mix", "group-write.mix", "private.mix"]
        );
    }

    #[cfg(unix)]
    #[test]
    fn write_mix_file_follows_symlinks() {
        use std::os::unix::fs::{MetadataExt, symlink};

        let dir = TempDirGuard::new("symlink");
        let initial = [("ra2md.csf".to_owned(), b"original".to_vec())];
        let replacement = [("ra2md.csf".to_owned(), b"through-symlink".to_vec())];
        let expected_bytes = mix(&replacement);

        // Valid symlink `ra2md.mix -> back`: writes through to `back` in place
        // while keeping `ra2md.mix` as a symlink.
        let back = dir.path().join("back");
        let link = dir.path().join("ra2md.mix");
        write_mix_file(&back, &initial).unwrap();
        let back_before = std::fs::metadata(&back).unwrap();
        symlink("back", &link).unwrap();

        let len = write_mix_file(&link, &replacement).unwrap();
        assert_eq!(len, expected_bytes.len());
        assert!(
            std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(std::fs::read_link(&link).unwrap(), Path::new("back"));
        assert_eq!(std::fs::read(&back).unwrap(), expected_bytes);
        assert_eq!(std::fs::read(&link).unwrap(), expected_bytes);
        let back_after = std::fs::metadata(&back).unwrap();
        assert_eq!(
            (back_after.dev(), back_after.ino()),
            (back_before.dev(), back_before.ino())
        );
        assert_eq!(dir_entries(dir.path()), vec!["back", "ra2md.mix"]);

        // Dangling symlink `ra2md.mix -> missing`: creates `missing` with the
        // new MIX bytes while `ra2md.mix` remains a symlink.
        let dangling_dir = TempDirGuard::new("dangling-symlink");
        let missing = dangling_dir.path().join("missing");
        let dangling_link = dangling_dir.path().join("ra2md.mix");
        symlink("missing", &dangling_link).unwrap();
        assert!(!missing.exists());

        let dangling_len = write_mix_file(&dangling_link, &replacement).unwrap();
        assert_eq!(dangling_len, expected_bytes.len());
        assert!(
            std::fs::symlink_metadata(&dangling_link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            std::fs::read_link(&dangling_link).unwrap(),
            Path::new("missing")
        );
        assert!(missing.exists());
        assert_eq!(std::fs::read(&missing).unwrap(), expected_bytes);
        assert_eq!(std::fs::read(&dangling_link).unwrap(), expected_bytes);
        assert_eq!(
            dir_entries(dangling_dir.path()),
            vec!["missing", "ra2md.mix"]
        );
    }

    #[test]
    fn save_and_save_owned_produce_identical_archives() {
        let mut archives: Archives = BTreeMap::new();
        // Loose archives, including duplicate IDs, zero-length entries, and an
        // empty archive.
        archives.insert(
            "language.mix".to_owned(),
            vec![
                ("ra2md.csf".to_owned(), b"strings-a".to_vec()),
                ("empty.bin".to_owned(), Vec::new()),
                ("RA2MD.CSF".to_owned(), b"strings-b".to_vec()),
                ("z.txt".to_owned(), b"tail".to_vec()),
            ],
        );
        archives.insert("langmd.mix".to_owned(), Vec::new());
        archives.insert(
            "thememd.mix".to_owned(),
            vec![
                ("tune01.wav".to_owned(), b"RIFF-synth-1".to_vec()),
                ("tune02.wav".to_owned(), b"RIFF-synth-2".to_vec()),
            ],
        );
        // Nested inner archives packed into ra2md.mix.
        archives.insert(
            "local.mix".to_owned(),
            vec![
                ("rulesmd.ini".to_owned(), b"[General]\n".to_vec()),
                ("artmd.ini".to_owned(), b"[Art]\n".to_vec()),
            ],
        );
        archives.insert(
            "conquer.mix".to_owned(),
            vec![
                ("bldg.shp".to_owned(), vec![1, 2, 3, 4, 5]),
                ("unit.shp".to_owned(), Vec::new()),
            ],
        );
        archives.insert(
            "cache.mix".to_owned(),
            vec![("palette.pal".to_owned(), vec![0x2A; 768])],
        );
        archives.insert(
            "ties.mix".to_owned(),
            vec![
                ("same.bin".to_owned(), b"first".to_vec()),
                ("other.bin".to_owned(), b"abc".to_vec()),
                ("SAME.BIN".to_owned(), Vec::new()),
                ("same.bin".to_owned(), b"last".to_vec()),
                ("alpha.bin".to_owned(), b"12345".to_vec()),
            ],
        );

        let dir_borrowed = TempDirGuard::new("save-borrowed");
        let dir_owned = TempDirGuard::new("save-owned");

        let list_borrowed = save(&archives, dir_borrowed.path()).unwrap();
        let list_owned = save_owned(archives.clone(), dir_owned.path()).unwrap();
        assert_eq!(list_borrowed, list_owned);

        let expected_files = vec![
            "README.txt".to_owned(),
            "langmd.mix".to_owned(),
            "language.mix".to_owned(),
            "ra2.mix".to_owned(),
            "ra2md.mix".to_owned(),
            "thememd.mix".to_owned(),
        ];
        assert_eq!(dir_entries(dir_borrowed.path()), expected_files);
        assert_eq!(dir_entries(dir_owned.path()), expected_files);

        for (name, reported_size) in &list_borrowed {
            let bytes_a = std::fs::read(dir_borrowed.path().join(name)).unwrap();
            let bytes_b = std::fs::read(dir_owned.path().join(name)).unwrap();
            assert_eq!(bytes_a, bytes_b, "mismatch for {name}");
            assert_eq!(bytes_a.len(), *reported_size, "size mismatch for {name}");
        }

        // Verify loose and nested archives parse cleanly with expected contents.
        let keys = MixKeys::default();
        let ra2md_bytes = std::fs::read(dir_owned.path().join("ra2md.mix")).unwrap();
        let ra2md = MixArchive::new(&ra2md_bytes, &keys).unwrap();
        for inner_name in ["local.mix", "conquer.mix", "cache.mix"] {
            let inner_bytes = ra2md.get(id_hash(inner_name)).unwrap().unwrap();
            assert_eq!(inner_bytes, mix(&archives[inner_name]).as_slice());
            let inner_arc = MixArchive::new(inner_bytes, &keys).unwrap();
            for (file_name, content) in &archives[inner_name] {
                assert_eq!(
                    inner_arc.get(id_hash(file_name)).unwrap().unwrap(),
                    content.as_slice()
                );
            }
        }

        let ties = checked_mix(ra2md.get(id_hash("ties.mix")).unwrap().unwrap(), &keys).unwrap();
        let id = id_hash("same.bin");
        let matches: Vec<_> = ties
            .index
            .entries
            .iter()
            .filter(|entry| entry.id == id)
            .map(|entry| ties.read(entry).unwrap())
            .collect();
        assert_eq!(ties.index.entries.len(), 5);
        assert_eq!(matches, [b"first".as_slice(), b"", b"last"]);
        assert_eq!(ties.get(id).unwrap().unwrap(), b"first");

        let ra2_bytes = std::fs::read(dir_owned.path().join("ra2.mix")).unwrap();
        let ra2 = MixArchive::new(&ra2_bytes, &keys).unwrap();
        assert_eq!(
            ra2.get(id_hash("filler.ini")).unwrap().unwrap(),
            b"; Nothing here.\n"
        );
        assert_eq!(
            std::fs::read(dir_owned.path().join("README.txt")).unwrap(),
            README_BYTES
        );

        // Passing IndexOrder::AsGiven after mix_slices must stay bit-identical
        // to MixWriter::write_slices (SignedAscending), even with duplicate IDs
        // and zero-length entries.
        let dup_files = &archives["ties.mix"];
        let slices = mix_slices(dup_files);
        assert_eq!(
            mix(dup_files),
            MixWriter::write_slices(&WriteLayout::Plain, &slices)
        );
    }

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

    // Keep every decoded field, including whether a shadow column is present.
    // Only well-formed spans in non-zero modes can be regrouped freely.
    // spec: S-0105 claims 30, 35, 36
    fn same_vxl(before: &[u8], after: &[u8]) -> bool {
        let mut a = Vxl::parse(before).unwrap();
        let mut b = Vxl::parse(after).unwrap();
        for limb in a.limbs.iter_mut().chain(&mut b.limbs) {
            if limb.normals_mode == 0 {
                continue;
            }
            let nz = usize::from(limb.size[2]);
            for column in limb.columns.iter_mut().flatten() {
                // The parser validates spans up to the first one reaching Nz.
                // Top-down traversal starts at the other end of the bytes.
                let (mut z, mut pos) = (0, 0);
                while z < nz {
                    let count = usize::from(column[pos + 1]);
                    z += usize::from(column[pos]) + count;
                    pos += 3 + 2 * count;
                }
                if z != nz || pos != column.len() {
                    return false;
                }
                column.clear();
            }
        }
        a == b
    }

    // The synthetic writer packs frame data directly after the headers,
    // without gaps. Shared frames point back to an earlier payload.
    fn sprite_offsets(sprite: &Shp<'_>, len: usize) -> Option<Vec<usize>> {
        let mut offsets = vec![len];
        for frame in &sprite.frames {
            let start = frame.offset as usize;
            if start >= len || (start == 0) != (frame.width == 0 || frame.height == 0) {
                return None;
            }
            if start != 0 {
                offsets.push(start);
            }
        }
        offsets.sort_unstable();
        (offsets[0] == HEADER_LEN + sprite.frames.len() * FRAME_HEADER_LEN).then_some(offsets)
    }

    fn same_sprite(before: &[u8], after: &[u8]) -> bool {
        let a = Shp::parse(before).unwrap();
        let b = Shp::parse(after).unwrap();
        if (a.width, a.height, a.frames.len()) != (b.width, b.height, b.frames.len()) {
            return false;
        }
        let (Some(a_offsets), Some(b_offsets)) = (
            sprite_offsets(&a, before.len()),
            sprite_offsets(&b, after.len()),
        ) else {
            return false;
        };
        let payload = |offset: u32, offsets: &[usize]| {
            let start = offset as usize;
            if start == 0 {
                return 0..0;
            }
            let next = offsets.partition_point(|&pos| pos <= start);
            start..offsets[next]
        };
        for (i, (mut left, mut right)) in a
            .frames
            .iter()
            .copied()
            .zip(b.frames.iter().copied())
            .enumerate()
        {
            if before[payload(left.offset, &a_offsets)] != after[payload(right.offset, &b_offsets)]
            {
                return false;
            }
            // Preserve the empty-frame marker but allow a shared payload.
            left.offset = u32::from(left.offset != 0);
            right.offset = u32::from(right.offset != 0);
            if left != right || a.decode_frame_stats(i).unwrap() != b.decode_frame_stats(i).unwrap()
            {
                return false;
            }
        }
        true
    }

    fn shares_frame_data(bytes: &[u8]) -> bool {
        let mut offsets = std::collections::BTreeSet::new();
        Shp::parse(bytes)
            .unwrap()
            .frames
            .iter()
            .any(|frame| !frame.is_empty() && !offsets.insert(frame.offset))
    }

    fn sprite_frame(w: u32, h: u32, pixels: Vec<u8>) -> WriteFrame {
        WriteFrame {
            x: 0,
            y: 0,
            image: IndexedImage::new(w, h, pixels).unwrap(),
            compression: 3,
        }
    }

    #[test]
    fn comparison_ignores_only_span_grouping_and_frame_offsets() {
        use glasnost_fmt::vxl::{VxlWriter, synthetic_model};

        let mut model = synthetic_model();
        model.limbs.truncate(1);
        let limb = &mut model.limbs[0];
        let col = usize::from(limb.size[0]) + 2;
        limb.voxels.retain(|v| (v.x, v.y) != (2, 1));
        limb.columns[col] = Some(vec![limb.size[2], 0, 0]);
        let writer = VxlWriter { model: &model };
        let plain = writer.write();
        let packed = writer.write_packed();
        assert_ne!(plain, packed);
        assert!(same_vxl(&plain, &packed));
        model.limbs[0].voxels[0].color ^= 1;
        assert!(!same_vxl(&plain, &VxlWriter { model: &model }.write()));
        model.limbs[0].voxels[0].color ^= 1;
        model.limbs[0].columns[col] = None;
        assert!(!same_vxl(&plain, &VxlWriter { model: &model }.write()));

        // Mode 0 reads the actual span bytes. Change just the last tailer
        // byte (normals mode) in these otherwise equivalent encodings.
        let (mut plain, mut packed) = (plain, packed);
        *plain.last_mut().unwrap() = 0;
        *packed.last_mut().unwrap() = 0;
        assert!(!same_vxl(&plain, &packed));

        let frame = WriteFrame {
            x: 1,
            y: 2,
            ..sprite_frame(4, 2, vec![0, 5, 6, 0, 7, 0, 0, 8])
        };
        let mut sprite = ShpWriter {
            width: 12,
            height: 10,
            frames: vec![frame.clone(), sprite_frame(0, 0, vec![]), frame],
        };
        let shared = sprite.write();
        let payload = HEADER_LEN + sprite.frames.len() * FRAME_HEADER_LEN;
        let mut split = shared.clone();
        let offset = split.len() as u32;
        split.extend_from_slice(&shared[payload..]);
        split[payload - 4..payload].copy_from_slice(&offset.to_le_bytes());
        assert!(shares_frame_data(&shared));
        assert!(!shares_frame_data(&split));
        assert!(same_sprite(&shared, &split));
        *split.last_mut().unwrap() ^= 1;
        assert!(!same_sprite(&shared, &split));
        sprite.frames[2].x += 1;
        assert!(!same_sprite(&shared, &sprite.write()));
    }

    // spec: S-0105 claim 36
    #[test]
    fn comparison_rejects_vxl_spans_past_the_column_height() {
        use glasnost_fmt::vxl::{LIMB_TAILER_LEN, VxlWriter, synthetic_model};

        let mut model = synthetic_model();
        model.limbs.truncate(1);
        let limb = &mut model.limbs[0];
        limb.size = [1, 1, 3];
        limb.voxels.truncate(1);
        limb.voxels[0].color = 7;
        let valid = VxlWriter { model: &model }.write();
        let end = valid.len() - LIMB_TAILER_LEN;
        assert_eq!(&valid[end - 8..end], &[0, 1, 7, 0, 1, 2, 0, 0]);

        // The last skip alone now fills the grid when read top-down.
        let mut overshoot = valid.clone();
        overshoot[end - 3] = 3;
        // At height one the parser stops before the last span altogether.
        let mut trailing = valid.clone();
        let height = trailing.len() - 2;
        trailing[height] = 1;
        model.limbs[0].size[2] = 1;
        let short = VxlWriter { model: &model }.write();
        for (good, bad) in [(valid, overshoot), (short, trailing)] {
            assert_eq!(
                Vxl::parse(&good).unwrap().limbs[0].voxels,
                Vxl::parse(&bad).unwrap().limbs[0].voxels
            );
            assert!(!same_vxl(&good, &bad));
            assert!(!same_vxl(&bad, &good));
        }
    }

    #[test]
    fn comparison_rejects_sprite_data_inside_the_header() {
        let valid = ShpWriter {
            width: 3,
            height: 1,
            frames: vec![sprite_frame(1, 1, vec![1])],
        }
        .write();
        let mut invalid = valid.clone();
        let payload = HEADER_LEN + FRAME_HEADER_LEN;
        invalid[payload - 4..payload].copy_from_slice(&2u32.to_le_bytes());
        assert_eq!(
            Shp::parse(&valid).unwrap().decode_frame(0).unwrap(),
            Shp::parse(&invalid).unwrap().decode_frame(0).unwrap()
        );
        assert!(!same_sprite(&valid, &invalid));
        assert!(!same_sprite(&invalid, &valid));
    }

    #[test]
    fn comparison_rejects_changed_sprite_payloads_with_identical_pixels() {
        let mut row = vec![0; 18];
        row[0] = 3;
        row[8] = 4;
        row[17] = 9;
        let valid = ShpWriter {
            width: 18,
            height: 2,
            frames: vec![
                sprite_frame(18, 1, row),
                sprite_frame(2, 2, vec![7, 0, 8, 9]),
            ],
        }
        .write();
        let payload = HEADER_LEN + 2 * FRAME_HEADER_LEN;
        let second = Shp::parse(&valid).unwrap().frames[1].offset as usize;
        let decode = |bytes: &[u8]| Shp::parse(bytes).unwrap().decode_frame_stats(1).unwrap();
        let (image, stats) = decode(&valid);

        let mut clamped = valid.clone();
        clamped[second + 4] = 3;
        assert_eq!(decode(&clamped).1.clamped_runs_unusual, 1);
        // The first row's pixel bytes also form two rows [7] and [8, 9].
        let mut shifted = valid.clone();
        shifted[payload - 4..payload].copy_from_slice(&((payload + 2) as u32).to_le_bytes());
        assert_eq!(decode(&shifted).1.short_rows, 1);
        let mut trailing = valid.clone();
        trailing.push(0);
        assert_eq!(decode(&trailing).1, stats);
        for bad in [clamped, shifted, trailing] {
            assert_eq!(decode(&bad).0, image);
            assert!(!same_sprite(&valid, &bad));
            assert!(!same_sprite(&bad, &valid));
        }
    }

    fn checked_mix<'a>(bytes: &'a [u8], keys: &MixKeys) -> glasnost_fmt::Result<MixArchive<'a>> {
        use glasnost_fmt::Error::Invalid;

        if !bytes.starts_with(&[0; 4]) {
            return Err(Invalid("expected plain MIX flags"));
        }
        let archive = MixArchive::new(bytes, keys)?;
        archive.index.check_consistent(bytes.len() as u64)?;
        let mut offset = 0;
        for entry in &archive.index.entries {
            if entry.offset != offset {
                return Err(Invalid("MIX entries must be contiguous in index order"));
            }
            offset += entry.size;
        }
        if offset != archive.index.body_size {
            return Err(Invalid("unindexed bytes at the end of the MIX body"));
        }
        Ok(archive)
    }

    #[test]
    fn comparison_rejects_incorrect_mix_body_size() {
        let keys = MixKeys::default();
        let valid = mix(&[("a.bin".to_owned(), vec![7])]);
        let mut invalid = valid.clone();
        // Plain MIX has four bytes of flags and a two-byte entry count.
        invalid[6..10].copy_from_slice(&2u32.to_le_bytes());
        let id = id_hash("a.bin");
        assert_eq!(
            checked_mix(&valid, &keys)
                .unwrap()
                .get(id)
                .unwrap()
                .unwrap(),
            MixArchive::new(&invalid, &keys)
                .unwrap()
                .get(id)
                .unwrap()
                .unwrap()
        );
        assert!(checked_mix(&invalid, &keys).is_err());
        // The declared size now matches, but the extra byte has no entry.
        invalid.push(0);
        assert!(checked_mix(&invalid, &keys).is_err());
    }

    fn check_index(a: &MixArchive<'_>, b: &MixArchive<'_>, name: &str, count: usize) {
        assert_eq!(a.index.entries.len(), count, "entry count in {name}");
        assert!(!a.index.has_duplicate_ids(), "duplicate IDs in {name}");
        assert!(
            a.index
                .entries
                .iter()
                .map(|e| e.id)
                .eq(b.index.entries.iter().map(|e| e.id)),
            "MIX IDs or entry order changed in {name}"
        );
    }

    /// Set `GLASNOST_TMP_BASELINE` to a clean output directory from the base
    /// revision's release freepack binary. Run this test in release with
    /// `-- --ignored --nocapture` to compare both serialized packs.
    #[test]
    #[ignore = "requires GLASNOST_TMP_BASELINE and builds the full free pack"]
    fn full_pack_decoded_parity_matches_base() {
        let base = PathBuf::from(
            std::env::var_os("GLASNOST_TMP_BASELINE")
                .expect("set GLASNOST_TMP_BASELINE to the base revision's freepack output"),
        );
        assert_eq!(
            std::fs::read(base.join("README.txt")).unwrap(),
            README_BYTES
        );
        let current = TempDirGuard::new("parity");
        let archives = build();
        // MIX stores only IDs. Keep the names to select the decoder, then
        // exercise the same consuming save path as the release binary.
        let names: Vec<_> = archives
            .iter()
            .map(|(name, files)| {
                (
                    name.clone(),
                    files.iter().map(|(n, _)| n.clone()).collect::<Vec<_>>(),
                )
            })
            .collect();
        save_owned(archives, current.path()).unwrap();
        let files = dir_entries(current.path());
        assert_eq!(files, dir_entries(&base));
        let keys = MixKeys::default();
        for file in ["README.txt", "ra2.mix"] {
            let old = std::fs::read(base.join(file)).unwrap();
            let new = std::fs::read(current.path().join(file)).unwrap();
            if file == "ra2.mix" {
                checked_mix(&old, &keys).unwrap();
                checked_mix(&new, &keys).unwrap();
            }
            assert!(old == new, "{file} changed");
        }

        let old = std::fs::read(base.join("ra2md.mix")).unwrap();
        let new = std::fs::read(current.path().join("ra2md.mix")).unwrap();
        let a = checked_mix(&old, &keys).unwrap();
        let b = checked_mix(&new, &keys).unwrap();
        let inner = names.iter().filter(|(n, _)| !loose(n)).count();
        check_index(&a, &b, "ra2md.mix", inner);
        let (mut models, mut sprites, mut other) = (0, 0, 0);
        let (mut packed_voxels, mut shared_frames) = (false, false);
        for (archive, entries) in &names {
            let (loose_a, loose_b);
            let (before, after) = if loose(archive) {
                loose_a = std::fs::read(base.join(archive)).unwrap();
                loose_b = std::fs::read(current.path().join(archive)).unwrap();
                (loose_a.as_slice(), loose_b.as_slice())
            } else {
                let id = id_hash(archive);
                (a.get(id).unwrap().unwrap(), b.get(id).unwrap().unwrap())
            };
            let old = checked_mix(before, &keys).unwrap();
            let new = checked_mix(after, &keys).unwrap();
            check_index(&old, &new, archive, entries.len());
            for name in entries {
                let id = id_hash(name);
                let before = old.get(id).unwrap().unwrap();
                let after = new.get(id).unwrap().unwrap();
                let lower = name.to_ascii_lowercase();
                let same = if lower.ends_with(".vxl") {
                    models += 1;
                    packed_voxels |= after.len() < before.len();
                    same_vxl(before, after)
                } else if lower.ends_with(".shp") || lower.ends_with(".sha") {
                    sprites += 1;
                    if !shared_frames && after.len() < before.len() {
                        shared_frames = !shares_frame_data(before) && shares_frame_data(after);
                    }
                    same_sprite(before, after)
                } else {
                    other += 1;
                    before == after
                };
                assert!(same, "mismatch in {archive}/{name}");
            }
        }
        assert!(models > 0 && sprites > 0 && other > 0);
        assert!(
            packed_voxels && shared_frames,
            "expected smaller VXL data and newly shared sprite frames relative to the base revision. Check GLASNOST_TMP_BASELINE"
        );
        eprintln!(
            "{} archives, {models} VXL, {sprites} sprites, {other} byte-identical entries",
            names.len()
        );
    }

    #[test]
    fn hd_generators_produce_aligned_2x_assets() {
        let icons = cameo::hd_icons(HD_SCALE);
        assert!(
            icons.len() >= 100,
            "expected full cameo set, got {}",
            icons.len()
        );
        assert!(icons.iter().any(|(n, _)| n == "XXICON.PNG"));
        assert!(icons.iter().any(|(n, _)| n == "MEYARDIC.PNG"));
        for (name, png) in &icons {
            assert!(name.ends_with(".PNG"), "unexpected icon name {name}");
            assert!(
                png.len() > 24 && &png[..8] == b"\x89PNG\r\n\x1a\n",
                "invalid PNG header for {name}"
            );
            let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
            let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
            assert_eq!((w, h), (120, 96), "unexpected HD icon size for {name}");
        }

        let check_shp = |label: &str, lo_bytes: &[u8], hi_bytes: &[u8]| {
            let lo = Shp::parse(lo_bytes).unwrap();
            let hi = Shp::parse(hi_bytes).unwrap();
            assert_eq!(
                lo.frames.len(),
                hi.frames.len(),
                "{label} frame count mismatch"
            );
            assert_eq!(
                (hi.width, hi.height),
                (lo.width * HD_SCALE as u16, lo.height * HD_SCALE as u16),
                "{label} canvas dimensions not scaled by {HD_SCALE}"
            );
            for (i, f) in hi.frames.iter().enumerate() {
                assert_eq!(f.x % HD_SCALE as u16, 0, "{label} frame {i} x not aligned");
                assert_eq!(f.y % HD_SCALE as u16, 0, "{label} frame {i} y not aligned");
                assert_eq!(
                    f.width % HD_SCALE as u16,
                    0,
                    "{label} frame {i} w not aligned"
                );
                assert_eq!(
                    f.height % HD_SCALE as u16,
                    0,
                    "{label} frame {i} h not aligned"
                );
            }
        };

        check_shp(
            "crate_box",
            &terrain::crate_box(0),
            &terrain::crate_box_scaled(0, HD_SCALE),
        );
        check_shp(
            "smudge",
            &terrain::smudge(Theater::Temperate, 1, false, 0),
            &terrain::smudge_scaled(Theater::Temperate, 1, false, 0, HD_SCALE),
        );
        check_shp(
            "infantry MEWARD",
            &infantry::sprite("MEWARD"),
            &infantry::sprite_scaled("MEWARD", HD_SCALE),
        );

        let lens = building_lens(Role::Gun.size());
        let hlens = lens.scaled(HD_SCALE);
        let up = buildup::frames(Style::Kiln, Role::Gun);
        let lo_mk = sprite::shp_shadowed(
            up.iter().map(|m| lens.body(m)).collect(),
            up.iter().map(|m| lens.shadow(m)).collect(),
        );
        let hi_mk = sprite::shp_shadowed_scaled(
            up.iter().map(|m| hlens.body(m)).collect(),
            up.iter().map(|m| hlens.shadow(m)).collect(),
            HD_SCALE,
        );
        let parsed_mk = Shp::parse(&lo_mk).unwrap();
        assert_eq!(parsed_mk.frames.len(), buildup::FRAMES * 2);
        check_shp("buildup KIGUNNMK", &lo_mk, &hi_mk);
    }

    #[test]
    fn hd_garrisoned_building_produces_aligned_occupied_frames() {
        let paint = palette::HOUSE..palette::HOUSE + 16;
        for (c, name) in [(Civil::Cottage, "CVCOTT"), (Civil::Tower, "CVTOWR")] {
            let items = building(
                name,
                c.size(),
                None,
                HD_SCALE,
                Some(c.garrisoned_model()),
                |t| c.model(t),
            );
            let file = format!("{name}.SHP");
            let lo_bytes = &items
                .iter()
                .find(|(ar, n, _)| ar == "conquer.mix" && n == &file)
                .unwrap()
                .2;
            let hi_bytes = &items
                .iter()
                .find(|(ar, n, _)| ar == HD_ARCHIVE && n == &file)
                .unwrap()
                .2;
            let lo = Shp::parse(lo_bytes).unwrap();
            let hi = Shp::parse(hi_bytes).unwrap();
            assert_eq!(lo.frames.len(), 8);
            assert_eq!(hi.frames.len(), 8);
            assert_eq!(
                (hi.width, hi.height),
                (lo.width * HD_SCALE as u16, lo.height * HD_SCALE as u16)
            );
            for (i, f) in hi.frames.iter().enumerate() {
                assert_eq!(f.x % HD_SCALE as u16, 0, "{name} HD frame {i} x");
                assert_eq!(f.y % HD_SCALE as u16, 0, "{name} HD frame {i} y");
                assert_eq!(f.width % HD_SCALE as u16, 0, "{name} HD frame {i} w");
                assert_eq!(f.height % HD_SCALE as u16, 0, "{name} HD frame {i} h");
            }
            for (label, shp, min_f2, min_f3) in
                [("1x", &lo, 45usize, 20usize), ("2x", &hi, 180, 80)]
            {
                let f0 = shp.decode_on_canvas(0).unwrap();
                let f2 = shp.decode_on_canvas(2).unwrap();
                let f3 = shp.decode_on_canvas(3).unwrap();
                let house_px = |img: &glasnost_fmt::image::IndexedImage| {
                    img.pixels().iter().filter(|p| paint.contains(p)).count()
                };
                assert_eq!(house_px(&f0), 0, "{name} ({label}) frame 0");
                assert!(house_px(&f2) >= min_f2, "{name} ({label}) frame 2");
                assert!(house_px(&f3) >= min_f3, "{name} ({label}) frame 3");
            }
        }
    }
}
