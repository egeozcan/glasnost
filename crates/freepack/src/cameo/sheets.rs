//! Original sidebar art. Each row of keys names one row on the sheet.
//! Keep the keys with the art so reordering the rules never swaps pictures.

use std::collections::BTreeMap;

use super::{H, Rgb, W};

const ROWS: usize = 3;
const COLUMNS: usize = 3;
const WIDTH: usize = W as usize;
const HEIGHT: usize = 40;

#[rustfmt::skip]
const SHEETS: &[(&[u8], [&str; ROWS * COLUMNS])] = &[
    (
        include_bytes!("../../cameos/meridian-works.ppm"),
        [
            "MEYARD", "MEPOWR", "MEREFN",
            "MEBARR", "MEFACT", "MERADR",
            "MELABO", "MEPADS", "MEDOCK",
        ],
    ),
    (
        include_bytes!("../../cameos/meridian-defense.ppm"),
        [
            "MEDEPO", "MEGUNN", "MEFLAK",
            "MEHEVY", "MESTRK", "MESUPP",
            "MEMINT", "MEWALL", "AegisDome",
        ],
    ),
    (
        include_bytes!("../../cameos/meridian-fleet.ppm"),
        [
            "MEFOUND", "MEGLEAN", "MESKIFF",
            "MEHALO", "MEVIGIL", "MELENS",
            "MEBARGE", "MEKEEL", "MESPIRE",
        ],
    ),
    (
        include_bytes!("../../cameos/meridian-command.ppm"),
        [
            "MEWARD", "MEARC", "MEWRIGHT",
            "MEAEGIS", "MEAUREL", "CVMAN",
            "MESWIFT", "MEKITE", "HaloStorm",
        ],
    ),
    (
        include_bytes!("../../cameos/kiln-works.ppm"),
        [
            "KIYARD", "KIPOWR", "KIREFN",
            "KIBARR", "KIFACT", "KIRADR",
            "KILABO", "KIPADS", "KIDOCK",
        ],
    ),
    (
        include_bytes!("../../cameos/kiln-defense.ppm"),
        [
            "KIDEPO", "KIGUNN", "KIFLAK",
            "KIHEVY", "KISTRK", "KISUPP",
            "KIMINT", "KIWALL", "SlagPlating",
        ],
    ),
    (
        include_bytes!("../../cameos/kiln-fleet.ppm"),
        [
            "KIWORKS", "KIHAUL", "KIRIVET",
            "KIANVIL", "KIRATTLE", "KITHUMP",
            "KICRATE", "KITUG", "KIDREAD",
        ],
    ),
    (
        include_bytes!("../../cameos/kiln-command.ppm"),
        [
            "KISTOKE", "KIBOIL", "KIFITTER",
            "KIBURN", "KIFOREM", "CVWORK",
            "KIBOMB", "KIGYRO", "FurnaceRocket",
        ],
    ),
    (
        include_bytes!("../../cameos/choir-works.ppm"),
        [
            "VCYARD", "VCPOWR", "VCREFN",
            "VCBARR", "VCFACT", "VCRADR",
            "VCLABO", "VCPADS", "VCDOCK",
        ],
    ),
    (
        include_bytes!("../../cameos/choir-defense.ppm"),
        [
            "VCDEPO", "VCGUNN", "VCFLAK",
            "VCHEVY", "VCSTRK", "VCSUPP",
            "VCMINT", "VCWALL", "FarWhisper",
        ],
    ),
    (
        include_bytes!("../../cameos/choir-fleet.ppm"),
        [
            "VCMOTHER", "VCGRAZE", "VCBEETLE",
            "VCBEHEM", "VCTHORN", "VCSNAIL",
            "VCLOUSE", "VCEEL", "VCKRAKEN",
        ],
    ),
    (
        include_bytes!("../../cameos/choir-command.ppm"),
        [
            "VCACOLY", "VCSPIT", "VCGRAFT",
            "VCHOUND", "VCCANTOR", "CVWOMAN",
            "VCMOTH", "VCWASP", "GrandChorus",
        ],
    ),
];

/// Read our fixed-size binary PPM sheets. The eight rows below the art
/// belong to the name and the lower bevel. A long name also covers part
/// of the foreground.
pub(super) fn artwork() -> BTreeMap<&'static str, Vec<Rgb>> {
    let mut pictures = BTreeMap::new();
    for &(sheet, keys) in SHEETS {
        let data = sheet
            .strip_prefix(b"P6\n180 120\n255\n")
            .expect("180x120 RGB cameo sheet");
        assert_eq!(data.len(), ROWS * HEIGHT * COLUMNS * WIDTH * 3);
        let pixels = data.as_chunks::<3>().0;
        for (i, id) in keys.into_iter().enumerate() {
            let x = i % COLUMNS * WIDTH;
            let y = i / COLUMNS * HEIGHT;
            let mut p = Vec::with_capacity(WIDTH * H as usize);
            for row in y..y + HEIGHT {
                let start = row * COLUMNS * WIDTH + x;
                p.extend(
                    pixels[start..start + WIDTH]
                        .iter()
                        .map(|rgb| rgb.map(|c| f32::from(c) / 255.0)),
                );
            }
            p.resize(WIDTH * H as usize, [0.06, 0.07, 0.08]);
            assert!(pictures.insert(id, p).is_none(), "duplicate cameo for {id}");
        }
    }
    pictures
}
