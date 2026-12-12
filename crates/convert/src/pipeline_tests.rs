//! Regression tests for the map and rules import pipeline (#570, #571).

use std::cell::Cell;
use std::rc::Rc;

use glasnost_fmt::vxl::{VxlWriter, synthetic_model};
use glasnost_rules::layers::Layers;
use glasnost_vfs::source::MemSource;
use glasnost_vfs::{GameOptions, PickedFile};
use pollster::block_on;

use super::*;
use map::synth::{MapText, Record, overlay_stream, record_bytes};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Counts {
    maps: usize,
    art: usize,
    builds: usize,
    decodes: usize,
}

thread_local! {
    static COUNTS: Cell<Counts> = Cell::default();
}

pub fn count_parse(name: &str) {
    let mut c = COUNTS.get();
    match name {
        "map" => c.maps += 1,
        crate::inputs::ART => c.art += 1,
        _ => return,
    }
    COUNTS.set(c);
}

pub fn count_build() {
    let mut c = COUNTS.get();
    c.builds += 1;
    COUNTS.set(c);
}

pub fn count_decode() {
    let mut c = COUNTS.get();
    c.decodes += 1;
    COUNTS.set(c);
}

const BASE: &str = "[BuildingTypes]\n0=Post\n[Post]\nImage=Roof\nAlternateArcticArt=yes\nBunker=yes\nUnitRepair=yes\nStrength=50\n\
    [VehicleTypes]\n0=Cart\n[Cart]\nSpeed=3\nSpeed=4\n\
    [Animations]\n0=Glow\n[Particles]\n0=Mist\n[OverlayTypes]\n0=Vent\n[Vent]\nCellAnim=Glow\n\
    [VoxelAnims]\n0=Shard\n1=Lost\n[Shard]\nVoxelIndex=999\n[Lost]\nDamage=5\n";
const ART: &str = "[Roof]\nFoundation=1x1\nAnimIdle=7\nBuildup=Rise\n\
    [RoofA]\nFoundation=3x3\nAnimIdle=9\nBuildup=Rise\n\
    [Glow]\nIsFlamingGuy=yes\nSpawnsParticle=Mist\nNumParticles=2\nRate=3\nRate=4\n";
const SNOW: &str = "[TileSet0000]\nFileName=tile\nTilesInSet=2\nLastTilesInSet=1\n\
                    [TileSet0001]\nFileName=stone\nTilesInSet=1\n";

fn install(art: Option<&str>) -> Vfs {
    let model = VxlWriter {
        model: &synthetic_model(),
    }
    .write();
    let mut files = vec![
        (inputs::BASE_RULES, BASE.as_bytes()),
        ("snowmd.ini", SNOW.as_bytes()),
        ("shard.vxl", &model),
        ("rise.shp", b"unreadable"),
    ];
    if let Some(text) = art {
        files.push((inputs::ART, text.as_bytes()));
    }
    let mut vfs = Vfs::default();
    block_on(
        vfs.mount_install(
            files
                .into_iter()
                .map(|(name, bytes)| PickedFile {
                    path: name.into(),
                    source: Rc::new(MemSource(bytes.to_vec())),
                })
                .collect(),
        ),
    );
    block_on(vfs.mount_startup(GameOptions {
        mod_layer: true,
        ..Default::default()
    }));
    vfs
}

fn map_file() -> InputFile {
    let map = MapText {
        ini: "[Basic]\nNewINIFormat=4\n[Map]\nSize=0,0,10,6\nLocalSize=1,2,8,3\nTheater=SNOW\n\
              [Cart]\nStrength=42\nStrength=45\n[Preview]\nSize=0,0,2,1\n"
            .into(),
        terrain: Some(record_bytes(&[Record {
            x: 1,
            y: 10,
            tile: 1,
            sub_tile: 0,
            level: 4,
            ice: 0,
        }])),
        overlay: Some(overlay_stream(255, &[(1, 10, 0)])),
        overlay_data: Some(overlay_stream(0, &[(1, 10, 7)])),
        preview: Some(vec![1, 2, 3]), // Short, so the decoder reports the pack's line.
    };
    InputFile {
        name: "map".into(),
        origin: "synthetic".into(),
        bytes: map.text().into_bytes(),
    }
}

/// Reference pipeline: use the public byte-based conversion, then do
/// the second, standalone build and merge warnings as before #571.
async fn reference(vfs: &mut Vfs, options: &ImportOptions) -> Import {
    let (mode, notes) = mode_file(vfs, options).await;
    let mut files =
        inputs::read_inputs(vfs, mode.as_deref(), options.map.clone(), options.ini).await;
    files.mode_name = mode;
    files.mode_warnings = notes;
    let mut result = convert(&files, options);
    if let Some(theater) = options.theater {
        let doc = files.art.as_ref().map_or_else(
            || Document::empty(options.ini),
            |f| Document::parse(&f.bytes, options.ini, &mut Vec::new()),
        );
        let notes = look_up_art(vfs, options, theater, &mut result, &doc).await;
        result.warnings.extend(notes);
        let (node, warnings) = sim::build(sim::SimInputs {
            outcome: &result.outcome,
            art: &doc,
            arts: Some(&result.arts),
            quirks: &options.quirks,
            art_quirks: &options.art,
            ini_quirks: &options.ini,
            sim_quirks: &options.sim,
        });
        sim::attach(&mut result.tree, node);
        for w in warnings {
            if !result.warnings.contains(&w) {
                result.warnings.push(w);
            }
        }
    }
    result
}

fn same_import(actual: &Import, expected: &Import) {
    assert_eq!(actual.warnings, expected.warnings);
    assert_eq!(actual.errors, expected.errors);
    assert_eq!(actual.tree, expected.tree);
    assert_eq!(actual.provenance, expected.provenance);
    assert_eq!(actual.arts, expected.arts);
    assert_eq!(actual.coverage, expected.coverage);
    assert_eq!(actual.art_file, expected.art_file);
    assert_eq!(actual.turret_tables, expected.turret_tables);
    let (a, b) = (&actual.outcome, &expected.outcome);
    assert_eq!(a.files, b.files);
    assert_eq!(a.registries, b.registries);
    assert_eq!(a.sides, b.sides);
    assert_eq!(a.globals, b.globals);
    assert_eq!(a.colour_add, b.colour_add);
    assert_eq!(a.colours, b.colours);
    assert_eq!(a.warnings, b.warnings);
}

/// spec: S-0005 claims 13 and 16, S-0006 claim 1, S-0007 claims 9 and 10,
/// S-0317 claim 23, S-0406 claim 18, S-0606 Edge cases, S-0613 Edge cases,
/// S-0615 claim 11. The plain and snow images produce different diagnostics.
#[test]
fn one_build_preserves_both_warning_groups() {
    for theater in [None, Some(Theater::Temperate), Some(Theater::Snow)] {
        let options = ImportOptions {
            theater,
            map: Some(map_file()),
            ..Default::default()
        };
        let mut vfs = install(Some(ART));
        COUNTS.take();
        let (actual, parses) = Document::count_parses(|| block_on(import(&mut vfs, &options)));
        assert_eq!(parses, 3, "base rules, map and art, once each");
        assert_eq!(
            COUNTS.take(),
            Counts {
                maps: 1,
                art: 1,
                builds: 1,
                decodes: 0
            }
        );
        let expected = block_on(reference(&mut install(Some(ART)), &options));
        same_import(&actual, &expected);
        if theater == Some(Theater::Snow) {
            let at = |needle: &str| {
                actual
                    .warnings
                    .iter()
                    .position(|w| w.message.contains(needle))
                    .unwrap_or_else(|| panic!("missing {needle}: {:#?}", actual.warnings))
            };
            let lookup = at("model Lost");
            assert!(at("1x1 foundation") < lookup);
            // spec: S-0606 claim 20. Both builds report this same warning.
            let shared = "both a tank bunker and a repair depot";
            assert!(at(shared) < lookup);
            assert_eq!(
                actual
                    .warnings
                    .iter()
                    .filter(|w| w.message.contains(shared))
                    .count(),
                1
            );
            assert!(lookup < at("3x3 foundation"));
            assert!(at("3x3 foundation") < at("its build-up has"));
            assert!(at("its build-up has") < at("no sprite frame count"));
            assert!(at("no sprite frame count") < at("VoxelIndex 999"));
            assert!(at("VoxelIndex 999") < at("overlay Vent CellAnim Glow"));
        }
    }
}

/// spec: S-0001 claims 5 and 12, S-0005 claim 16. Use the same quirks
/// for the required database check and conversion, even without a theater.
#[test]
fn required_art_errors_follow_the_parsed_sections() {
    for (text, needs_newline, missing) in [
        (None, false, true),
        (Some("[Empty]\n"), false, true),
        (Some("[Last]\nx=1"), true, true),
        (Some("[Last]\nx=1"), false, false),
    ] {
        let mut options = ImportOptions::default();
        options.ini.ini_final_line_needs_newline = needs_newline;
        let mut vfs = install(text);
        COUNTS.take();
        let (actual, parses) = Document::count_parses(|| block_on(import(&mut vfs, &options)));
        assert_eq!(
            parses,
            1 + usize::from(text.is_some()),
            "base rules and any art file"
        );
        assert_eq!(
            COUNTS.take(),
            Counts {
                art: usize::from(text.is_some()),
                builds: 1,
                ..Default::default()
            }
        );
        let names: Vec<_> = actual
            .errors
            .iter()
            .map(|e| e.split_once(' ').unwrap().0)
            .collect();
        assert_eq!(names, inputs::REQUIRED_DATABASES[usize::from(!missing)..]);
        same_import(&actual, &block_on(reference(&mut install(text), &options)));
        options.theater = Some(Theater::Snow);
        let with_lookup = block_on(import(&mut install(text), &options));
        same_import(
            &with_lookup,
            &block_on(reference(&mut install(text), &options)),
        );
    }
}

/// spec: S-0001, S-0002 claim 1, S-0006 claim 1, S-0009 claims 7, 12,
/// 13 and 24, S-0010 claim 1, S-0012. Compare with separate INI parses
/// for the rules layer and the catalogue-aware decode.
#[test]
fn game_load_shares_one_map_parse_and_decodes_once() {
    let file = map_file();
    let mut vfs = install(Some(ART));
    COUNTS.take();
    let (game, parses) = Document::count_parses(|| {
        block_on(game::load(
            &mut vfs,
            file.bytes.clone(),
            file.origin.clone(),
            Layers::REFERENCE,
        ))
    });
    assert_eq!(parses, 4, "base rules, map, art and theater, once each");
    assert_eq!(
        COUNTS.take(),
        Counts {
            maps: 1,
            art: 1,
            builds: 1,
            decodes: 1
        }
    );

    let mut vfs = install(Some(ART));
    let doc = Document::parse(&file.bytes, Default::default(), &mut Vec::new());
    let options = ImportOptions {
        map: Some(file),
        theater: Some(Theater::Snow),
        ..Default::default()
    };
    let expected = block_on(reference(&mut vfs, &options));
    same_import(&game.import, &expected);
    let duplicates: Vec<_> = game
        .import
        .warnings
        .iter()
        .filter(|w| w.message.contains("repeats in"))
        .map(|w| (w.file.as_str(), w.line))
        .collect();
    assert_eq!(
        duplicates,
        [
            ("rulesmd.ini (loose file rulesmd.ini)", 13),
            ("map (synthetic)", 9),
            ("artmd.ini (loose file artmd.ini)", 14),
        ]
    );
    let resolved =
        glasnost_rules::resolve_ruleset(Some((expected.tree, expected.provenance)), &[]).unwrap();
    let actual = game.resolved.unwrap();
    assert_eq!(actual.sim_rules_hash, resolved.sim_rules_hash);
    assert_eq!(actual.render_rules_hash, resolved.render_rules_hash);
    assert_eq!(actual.tree, resolved.tree);

    let data = Document::parse(SNOW.as_bytes(), Default::default(), &mut Vec::new());
    let catalogue = theater::Catalogue::read(&data, Theater::Snow);
    let (tiles, warnings) = block_on(catalogue.tile_catalogue_from(&vfs));
    assert_eq!(game.catalogue, catalogue);
    assert_eq!(game.tiles, Some(tiles));
    let mut problems = expected.errors;
    problems.extend(catalogue.warnings.iter().cloned());
    problems.extend(warnings);
    assert_eq!(game.problems, problems);

    let decoded = map::decode(
        &doc,
        &map::DecodeContext {
            catalogue: Some(&catalogue),
            ..Default::default()
        },
    );
    assert_eq!(game.map, decoded.map);
    // spec: S-0009 claim 8. The first set grew by one since authoring,
    // so the second set's first tile moves from index 1 to 2.
    let cell = game
        .map
        .cells
        .get(glasnost_map::CellXY::new(1, 10))
        .unwrap();
    assert_eq!((cell.tile, cell.level, cell.overlay_data), (2, 4, 7));
    let warnings: Vec<_> = decoded
        .warnings
        .iter()
        .map(|w| match w.line {
            Some(line) => format!("line {line}: {}", w.text),
            None => w.text.clone(),
        })
        .collect();
    assert!(warnings.iter().any(|w| w.contains("preview stream ends")));
    assert_eq!(game.map_warnings, warnings);
}
