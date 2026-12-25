//! Contact sheets of the pack's art and samples of its sound, to look at and
//! listen to: `cargo run --release -p glasnost-freepack --example sheets -- DIR`.

use std::path::PathBuf;

use glasnost_fmt::{hva::Hva, shp::Shp, vpl::Vpl, vxl::Vxl};
use glasnost_freepack::buildings::{Civil, Style};
use glasnost_freepack::solid::{Lens, Model, Picture};
use glasnost_freepack::{
    audio, cameo, fx, infantry, maps, pack, palette, panel, rules, speech, sprite, terrain, text,
    units,
};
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

/// A vehicle drawn by the game's own voxel drawer, in three directions.
fn vehicle(id: &str) -> Vec<Picture> {
    let vpl = Vpl::parse(&palette::lighting_table()).unwrap();
    let quirks = VoxelQuirks::default();
    let files = units::craft(id).files();
    let mut out = Vec::new();
    for (n, facing) in [0x2000u16, 0x6000, 0xC000].into_iter().enumerate() {
        let pose = voxel::vehicle_parts(facing, facing, 0, 16384, &quirks);
        let mut p = Picture::new(110, 100);
        for (part, model, motion) in &files {
            let at = match *part {
                "" => &pose.body,
                "TUR" => &pose.turret,
                _ => &pose.barrel,
            };
            let (model, motion) = (Vxl::parse(model).unwrap(), Hva::parse(motion).unwrap());
            let i = voxel::draw_part(
                &model,
                Some(&motion),
                n as u32 * 3,
                at,
                Some(&vpl),
                false,
                &quirks,
            )
            .unwrap();
            for y in 0..i.height {
                for x in 0..i.width {
                    let c = i.pixels[(y * i.width + x) as usize];
                    if c != 0 {
                        p.set(
                            x as i32 + i.offset[0] as i32 + 55,
                            y as i32 + i.offset[1] as i32 + 62,
                            c,
                        );
                    }
                }
            }
        }
        out.push(p);
    }
    out
}

fn sounds(dir: &std::path::Path) {
    let save = |name: String, p: glasnost_fmt::pcm::Pcm| {
        std::fs::write(dir.join(format!("{name}.wav")), p.to_wav()).unwrap();
    };
    for (id, lines) in text::LINES {
        for (i, l) in lines.iter().enumerate() {
            save(
                format!("voice-{id}-{i}"),
                audio::pcm(speech::line(l, speech::voice_of(id), 3), 0.9),
            );
        }
    }
    for id in ["NME", "NKI", "NVC"] {
        for n in text::NEWS {
            save(
                format!("news-{id}-{}", n.0),
                audio::pcm(speech::line(n.1, speech::voice_of(id), 3), 0.9),
            );
        }
    }
    for s in audio::SOUNDS {
        save(format!("sound-{}", s.name), s.take(0));
    }
    for i in 0..text::TUNES.len() {
        save(format!("tune-{i}"), audio::tune(i));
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
    if want("vehicles") {
        let v: Vec<_> = units::IDS.iter().flat_map(|i| vehicle(i)).collect();
        save("vehicles", &v, 12);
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
    if want("land") {
        land(&save);
    }
    if want("panel") {
        interface(&dir, &save);
    }
    if only.as_deref() == Some("sounds") {
        sounds(&dir);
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
}

fn effects(dir: &std::path::Path) {
    // The big ones on a sheet of their own, so that nothing is cut off.
    let (mut small, mut large) = (Vec::new(), Vec::new());
    for (name, keys) in rules::ANIMATIONS {
        let f = fx::frames(name);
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
        } else {
            large.extend(six.map(|(p, c)| vec![(middle(p, 300, 400), c)]));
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
