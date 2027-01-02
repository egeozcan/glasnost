//! `cargo run --release -p glasnost-freepack --example sheets -- DIR` writes
//! contact sheets of the art. Append `sounds` to export all sounds as WAVs,
//! `weapons` for every take of the firing sounds, `impacts` for hits and splashes,
//! `units` for unit responses, commands and movement, or `music` for just
//! the soundtrack, numbered and titled in play order.

use std::path::PathBuf;

use glasnost_fmt::{hva::Hva, shp::Shp, vpl::Vpl, vxl::Vxl};
use glasnost_freepack::buildings::{Civil, Style};
use glasnost_freepack::solid::{Lens, Model, Picture};
use glasnost_freepack::{
    audio, buildup, cameo, fx, infantry, maps, pack, palette, panel, rules, speech, sprite,
    terrain, text, units, voxels,
};
use glasnost_render::palette::{SLOT_POSITIONS, ramp};
use glasnost_render::voxel::{self, VoxelQuirks};

const STYLES: [Style; 3] = [Style::Meridian, Style::Kiln, Style::Choir];

/// A model on its shadow.
fn stand(m: &Model, w: i32, h: i32) -> Picture {
    let lens = Lens::centred(w, h);
    let mut p = lens.shadow(m);
    p.paste(&lens.body(m), 0, 0);
    p
}

/// The frames of a sprite file.
fn load(file: &[u8]) -> Vec<Picture> {
    let s = Shp::parse(file).unwrap();
    (0..s.frames.len())
        .filter_map(|i| {
            let i = s.decode_on_canvas(i).ok()?;
            Some(Picture {
                w: i.width() as i32,
                h: i.height() as i32,
                px: i.pixels().to_vec(),
            })
        })
        .collect()
}

/// The middle `w` by `h` of a picture.
fn middle(p: &Picture, w: i32, h: i32) -> Picture {
    let mut o = Picture::new(w, h);
    for y in 0..h {
        for x in 0..w {
            o.set(x, y, p.get(x + (p.w - w) / 2, y + (p.h - h) / 2));
        }
    }
    o
}

const FRAME: i32 = 128;
const ROW: i32 = 108;
const BASE: i32 = 70;

/// A vehicle drawn by the game's own voxel drawer. Keep one set of decoded
/// parts for all the views.
fn vehicle(id: &str, facings: &[u16], shadows: bool) -> Vec<Picture> {
    let vpl = Vpl::parse(&palette::lighting_table()).unwrap();
    let quirks = VoxelQuirks::default();
    let files: Vec<_> = units::craft(id)
        .files()
        .into_iter()
        .map(|(part, model, motion)| {
            let model = Vxl::parse(&model).unwrap();
            let motion = Hva::parse(&motion).unwrap();
            (part, voxel::VoxelModel::new(&model, Some(&motion), &quirks))
        })
        .collect();
    let mut out = Vec::new();
    for (n, &facing) in facings.iter().enumerate() {
        let pose = voxel::vehicle_parts(facing, facing, units::turret_offset(id), 16384, &quirks);
        let frame = n as u32 * 3;
        let mut p = Picture::new(FRAME, ROW);
        let mut paste = |i: voxel::PartImage, shadow: bool| {
            for y in 0..i.height {
                for x in 0..i.width {
                    let c = i.pixels[(y * i.width + x) as usize];
                    if c != 0 {
                        p.set(
                            x as i32 + i.offset[0] as i32 + FRAME / 2,
                            y as i32 + i.offset[1] as i32 + BASE,
                            if shadow { palette::SHADOW } else { c },
                        );
                    }
                }
            }
        };
        // spec: S-0105 claims 11, 29–31 (part order and shadow)
        let order = if pose.turret_first {
            ["", "TUR", "BARL"]
        } else {
            ["", "BARL", "TUR"]
        };
        for part in order {
            let Some((_, model)) = files.iter().find(|f| f.0 == part) else {
                continue;
            };
            let at = match part {
                "" => &pose.body,
                "TUR" => &pose.turret,
                _ => &pose.barrel,
            };
            if shadows && part.is_empty() {
                let air = matches!(
                    id,
                    "MESWIFT" | "KIBOMB" | "VCMOTH" | "MEKITE" | "KIGYRO" | "VCWASP"
                );
                if let Some(i) = voxel::draw_shadow(
                    model,
                    voxels::SHADOW_SECTION,
                    &pose.shadow,
                    frame,
                    air,
                    &quirks,
                ) {
                    paste(i, true);
                }
            }
            paste(
                voxel::draw_model(model, frame, at, Some(&vpl), false, &quirks).unwrap(),
                false,
            );
        }
        out.push(p);
    }
    out
}

fn sounds(dir: &std::path::Path, group: &str) {
    let save = |name: String, p: glasnost_fmt::pcm::Pcm| {
        std::fs::write(dir.join(format!("{name}.wav")), p.to_wav()).unwrap();
    };
    if matches!(group, "sounds" | "units") {
        for r in text::responses() {
            for i in 0..r.lines.len() {
                save(
                    format!("voice-{}-{}-{}", r.unit, r.action, i + 1),
                    r.take(i),
                );
            }
        }
    }
    if matches!(group, "weapons" | "impacts" | "units") {
        let reports = match group {
            "weapons" => rules::weapon_reports(),
            "impacts" => rules::impact_reports(),
            _ => audio::SOUNDS
                .iter()
                .filter(|s| s.unit_feedback())
                .map(|s| s.name)
                .collect(),
        };
        for sound in audio::SOUNDS.iter().filter(|s| reports.contains(s.name)) {
            for i in 0..sound.takes {
                save(format!("{}-{}", sound.name, i + 1), sound.take(i));
            }
        }
        return;
    }
    let music_only = group == "music";
    for (i, (_, title, _)) in text::TUNES.iter().enumerate() {
        let name = if music_only {
            format!("{:02} {title}", i + 1)
        } else {
            format!("tune-{i}")
        };
        save(name, audio::tune(i));
    }
    if music_only {
        return;
    }
    for (_, _, id) in text::ANNOUNCERS {
        for (i, n) in text::NEWS.iter().enumerate() {
            save(format!("news-{id}-{}", n.0), speech::announcement(id, i));
        }
    }
    for s in audio::SOUNDS {
        save(format!("sound-{}", s.name), s.take(0));
    }
}

fn main() {
    let dir = PathBuf::from(std::env::args().nth(1).expect("an output folder"));
    std::fs::create_dir_all(&dir).unwrap();
    let save = |n: &str, v: &[Picture], columns| {
        std::fs::write(dir.join(format!("{n}.png")), sprite::sheet(v, columns)).unwrap();
    };

    // A second argument asks for one group of sheets only.
    let only = std::env::args().nth(2);
    let want = |k: &str| only.as_deref().is_none_or(|o| o == k);
    if want("icons") {
        icons(&dir);
    }
    if want("buildings") {
        buildings(&dir, &save);
    }
    if only.as_deref() == Some("garrisoned") {
        garrisoned_sheet(&dir);
    }
    if only.as_deref() == Some("buildup") {
        buildup_sheets(&save);
    }
    if want("vehicles") {
        let v: Vec<_> = units::IDS
            .iter()
            .flat_map(|i| vehicle(i, &[0x2000, 0x6000, 0xC000], false))
            .collect();
        save("vehicles", &v, 12);
    }
    if only.as_deref() == Some("roster") {
        roster(&dir);
    }
    if want("infantry") {
        let v: Vec<_> = infantry::IDS
            .iter()
            .flat_map(|i| infantry::look(i))
            .collect();
        save("infantry", &v, 16);
    }
    if want("effects") {
        effects(&dir);
    }
    if want("projectiles") {
        let (mut shots, mut rockets) = (Vec::new(), Vec::new());
        for (_, file) in fx::projectiles() {
            let frames = load(&file);
            if frames.len() == 1 {
                rockets.extend(frames);
            } else {
                shots.extend((0..8).map(|i| middle(&frames[i * frames.len() / 8], 48, 44)));
            }
        }
        save("projectiles", &shots, 8);
        save("rockets", &rockets, 2);
    }
    if want("land") {
        land(&save);
    }
    if want("panel") {
        interface(&dir, &save);
    }
    if let Some(group @ ("sounds" | "music" | "weapons" | "impacts" | "units")) = only.as_deref() {
        sounds(&dir, group);
    }
}

type Save<'a> = &'a dyn Fn(&str, &[Picture], usize);

fn icons(dir: &std::path::Path) {
    let g = cameo::gallery();
    let icons: Vec<_> = g.icons.iter().map(|i| i.1.clone()).collect();
    std::fs::write(
        dir.join("icons.png"),
        sprite::sheet_in(&icons, 16, &g.colours),
    )
    .unwrap();
}

/// Keep the infantry at the same ground line as the vehicles.
fn soldiers(id: &str) -> Vec<Picture> {
    let poses = infantry::look(id);
    [1, 3, 4, 5]
        .into_iter()
        .map(|n| {
            let mut frame = Picture::new(FRAME, ROW);
            let p = &poses[n];
            frame.paste(p, (FRAME - p.w) / 2, BASE - p.h / 2);
            frame
        })
        .collect()
}

/// One row per role. Compare the three sides in the same four player
/// colours, with each production icon next to the unit it represents.
fn roster(dir: &std::path::Path) {
    const FACING: [u16; 4] = [0x4000, 0x2000, 0x8000, 0xC000];
    const MARGIN: i32 = cameo::W + 8;
    const COLUMN: i32 = MARGIN + FRAME * FACING.len() as i32;
    let gallery = cameo::gallery();
    let colours = [2, 1, 0, 3].map(|slot| {
        let mut p = *palette::master();
        let hsv = rules::COLOURS[SLOT_POSITIONS[slot]].1;
        // spec: S-0103 claim 6 (the player's ramp)
        let start = usize::from(palette::HOUSE);
        let shades = ramp(hsv).map(|c| [c.r, c.g, c.b].map(|v| f32::from(v) / 255.0));
        p[start..start + shades.len()].copy_from_slice(&shades);
        p
    });
    let sides = std::thread::scope(|scope| {
        let workers = rules::SIDES.map(|(prefix, ..)| {
            scope.spawn(move || {
                let fleet = units::fleet(prefix).map(|id| (id, vehicle(id, &FACING, true)));
                let troops = infantry::IDS
                    .into_iter()
                    .filter(|id| id.starts_with(prefix))
                    .map(|id| (id, soldiers(id)));
                fleet.chain(troops).collect::<Vec<_>>()
            })
        });
        workers.map(|w| w.join().unwrap())
    });
    let w = COLUMN * sides.len() as i32;
    let h = ROW * sides.iter().map(Vec::len).max().unwrap() as i32;
    let mut rgb = vec![0; (w * h * 3) as usize];
    for (side, rows) in sides.iter().enumerate() {
        for (row, (id, views)) in rows.iter().enumerate() {
            let key = format!("{id}IC");
            let icon = &gallery.icons.iter().find(|i| i.0 == key).unwrap().1;
            let ground = if row % 2 == 0 {
                [108, 108, 103]
            } else {
                [99, 99, 94]
            };
            for y in 0..ROW {
                for x in 0..COLUMN {
                    let bg = if x < MARGIN || y == 0 {
                        [32, 36, 41]
                    } else {
                        ground
                    };
                    let (c, p) = if x < MARGIN {
                        (icon.get(x - 4, y - (ROW - icon.h) / 2), &gallery.colours)
                    } else {
                        let slot = ((x - MARGIN) / FRAME) as usize;
                        (views[slot].get((x - MARGIN) % FRAME, y), &colours[slot])
                    };
                    let px = match c {
                        0 => bg,
                        palette::SHADOW => bg.map(|v| v / 2),
                        _ => p[usize::from(c)].map(|v| (v * 255.0) as u8),
                    };
                    let (x, y) = (side as i32 * COLUMN + x, row as i32 * ROW + y);
                    let at = (3 * (y * w + x)) as usize;
                    rgb[at..at + 3].copy_from_slice(&px);
                }
            }
        }
    }
    std::fs::write(
        dir.join("roster.png"),
        sprite::png(w as u32, h as u32, &rgb),
    )
    .unwrap();
}

fn buildings(dir: &std::path::Path, save: Save) {
    let mut v = Vec::new();
    for style in STYLES {
        for (role, _) in rules::ROLES {
            v.push(stand(&role.model(style, 0.1), 220, 220));
        }
    }
    save("buildings", &v, 8);
    for (i, s) in rules::SIDES.iter().enumerate() {
        std::fs::write(
            dir.join(format!("working-{}.png", s.0)),
            sprite::layered(&pack::working(i, 0.3), 8),
        )
        .unwrap();
        save(&format!("wrecks-{}", s.0), &pack::wrecks(i), 8);
    }
    let civil: Vec<_> = Civil::ALL
        .iter()
        .map(|c| stand(&c.model(0.1), 220, 220))
        .collect();
    save("civil", &civil, 5);
    garrisoned_sheet(dir);
}

fn garrisoned_sheet(dir: &std::path::Path) {
    let mut blue = *palette::master();
    let hsv = rules::COLOURS[SLOT_POSITIONS[2]].1;
    let start = usize::from(palette::HOUSE);
    let shades = ramp(hsv).map(|c| [c.r, c.g, c.b].map(|v| f32::from(v) / 255.0));
    blue[start..start + shades.len()].copy_from_slice(&shades);

    let pairs: Vec<_> = Civil::ALL
        .iter()
        .filter(|c| c.occupiable())
        .flat_map(|c| {
            [
                stand(&c.model(0.0), 220, 220),
                stand(&c.garrisoned_model(), 220, 220),
            ]
        })
        .collect();
    std::fs::write(
        dir.join("civil-garrisoned-red.png"),
        sprite::sheet(&pairs, 6),
    )
    .unwrap();
    std::fs::write(
        dir.join("civil-garrisoned-blue.png"),
        sprite::sheet_in(&pairs, 6, &blue),
    )
    .unwrap();
}

fn buildup_sheets(save: Save) {
    // 8 sampled frames across the 20-frame buildup per role, one row per role.
    const SAMPLES: [usize; 8] = [0, 2, 5, 8, 11, 14, 17, 19];
    for (code, _, style, _) in rules::SIDES {
        let frames: Vec<Picture> = std::thread::scope(|scope| {
            let hands: Vec<_> = rules::ROLES
                .iter()
                .map(|&(role, _)| {
                    scope.spawn(move || {
                        let all = buildup::frames(style, role);
                        SAMPLES
                            .iter()
                            .map(|&i| stand(&all[i], 220, 220))
                            .collect::<Vec<_>>()
                    })
                })
                .collect();
            hands
                .into_iter()
                .flat_map(|h| h.join().expect("buildup row"))
                .collect()
        });
        save(&format!("buildup-{code}"), &frames, SAMPLES.len());
    }
}

fn effects(dir: &std::path::Path) {
    // The big ones on a sheet of their own, so that nothing is cut off.
    let (mut small, mut large) = (Vec::new(), Vec::new());
    for (name, keys) in rules::animations() {
        let f = fx::frames(&name);
        // As the game shows them: some fade as they run, some are always
        // seen through.
        // spec: S-0109 claim 20
        let code = |i: usize| -> u8 {
            let done = i as f32 / f.len() as f32;
            match keys {
                k if k.contains("Translucent=yes") => {
                    [0.2, 0.4, 0.6].iter().filter(|t| done > **t).count() as u8
                }
                k if k.contains("Translucency=25") => 1,
                k if k.contains("Translucency=50") => 2,
                _ => 0,
            }
        };
        let six = (0..6)
            .map(|k| k * (f.len() - 1) / 5)
            .map(|i| (&f[i], code(i)));
        if f.iter().all(|p| p.w <= 100 && p.h <= 100) {
            small.extend(six.map(|(p, c)| vec![(middle(p, 100, 100), c)]));
        } else if f.iter().all(|p| p.w <= 300 && p.h <= 400) {
            large.extend(six.map(|(p, c)| vec![(middle(p, 300, 400), c)]));
        } else {
            let frames: Vec<_> = six.map(|(p, c)| vec![(p.clone(), c)]).collect();
            std::fs::write(
                dir.join(format!("effect-{name}.png")),
                sprite::layered(&frames, 3),
            )
            .unwrap();
        }
    }
    for (n, v, columns) in [("effects", small, 18), ("effects-large", large, 6)] {
        std::fs::write(dir.join(format!("{n}.png")), sprite::layered(&v, columns)).unwrap();
    }
}

fn land(save: Save) {
    let mut v = Vec::new();
    for t in terrain::THEATERS {
        v.extend((0..8).map(|i| stand(&terrain::plant(t, i), 120, 130)));
        v.extend((0..3).map(|i| stand(&terrain::rock(t, i), 120, 130)));
    }
    save("nature", &v, 11);
    let ore: Vec<_> = terrain::resources()
        .iter()
        .map(|r| load(&r.1).swap_remove(11))
        .collect();
    save("resources", &ore, 10);
    let walls: Vec<_> = STYLES
        .iter()
        .flat_map(|s| load(&terrain::wall(*s)).into_iter().take(48))
        .collect();
    save("walls", &walls, 16);
}

fn interface(dir: &std::path::Path, save: Save) {
    save(
        "buttons",
        &panel::buttons()
            .iter()
            .flat_map(|b| load(&b.1))
            .collect::<Vec<_>>(),
        12,
    );
    for (n, b) in panel::sprites() {
        save(&format!("ui-{}", n.to_lowercase()), &load(&b), 24);
    }
    for m in maps::MAPS {
        let f = m.field();
        let (w, h) = (2 * m.size.0, m.size.1);
        // A preview's rows stand for two rows of the map picture.
        let px = f.preview(w, h);
        let tall: Vec<u8> = px
            .chunks(w as usize * 3)
            .flat_map(|r| [r, r].concat())
            .collect();
        std::fs::write(
            dir.join(format!("map-{}.png", m.name)),
            sprite::png(w as u32, h as u32 * 2, &tall),
        )
        .unwrap();
    }
}
