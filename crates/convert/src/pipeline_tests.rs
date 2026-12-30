//! Regression tests for the map and rules import pipeline (#570, #571).

use std::cell::Cell;
use std::rc::Rc;

use glasnost_fmt::image::IndexedImage;
use glasnost_fmt::mix::{ENTRY_LEN, MixWriter, WriteLayout, id_hash, id_hash_bytes};
use glasnost_fmt::shp::{ShpWriter, WriteFrame};
use glasnost_fmt::vxl::{VxlWriter, synthetic_model};
use glasnost_rules::layers::Layers;
use glasnost_vfs::source::MemSource;
use glasnost_vfs::{GameOptions, PickedFile};
use pollster::block_on;

use super::*;
use crate::test_support::{CountingSource, overlapping_mix};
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
    assert_eq!(a.building_overlays, b.building_overlays);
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
    // Reusing the cached art document does not re-parse artmd.ini.
    let (art_doc, art_parses) = Document::count_parses(|| game.import.art_document());
    assert_eq!(art_parses, 0);
    assert!(art_doc.section(b"Roof").is_some());

    let mut vfs = install(Some(ART));
    let doc = Document::parse(&file.bytes, Default::default(), &mut Vec::new());
    let options = ImportOptions {
        map: Some(file.clone()),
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

    // `game::load_with(..., LoadOptions::for_play())` skips diagnostic-only
    // provenance, coverage and render_rules_hash while producing identical
    // simulation outputs, resolved tree, warnings, map, catalogue and tiles.
    let mut vfs_fast = install(Some(ART));
    let fast = block_on(game::load_with(
        &mut vfs_fast,
        file.bytes.clone(),
        file.origin.clone(),
        Layers::REFERENCE,
        game::LoadOptions::for_play(),
    ))
    .inputs;
    let fast_resolved = fast.resolved.unwrap();
    assert_eq!(fast_resolved.sim_rules_hash, resolved.sim_rules_hash);
    assert_eq!(fast_resolved.ruleset, resolved.ruleset);
    assert_eq!(fast_resolved.ids, resolved.ids);
    assert_eq!(fast_resolved.tree, resolved.tree);
    assert!(fast_resolved.render_rules_hash.is_empty());
    assert!(fast.import.coverage.is_empty());
    assert_eq!(fast.import.provenance, Provenance::default());
    assert_eq!(fast.import.warnings, game.import.warnings);
    assert_eq!(fast.import.errors, game.import.errors);
    assert_eq!(fast.import.arts, game.import.arts);
    assert_eq!(fast.map, game.map);
    assert_eq!(fast.map_warnings, game.map_warnings);
    assert_eq!(fast.catalogue, game.catalogue);
    assert_eq!(fast.tiles, game.tiles);
    assert_eq!(fast.problems, game.problems);

    // Mutating `import.art_file` (length-changing and same-length) invalidates
    // the cached `art_document`, and the replacement is cached for reuse.
    let mut mutated = fast.import;
    mutated
        .art_file
        .as_mut()
        .unwrap()
        .bytes
        .extend_from_slice(b"\n[AddedSection]\nKey=9\n");
    let (reparsed, reparses) = Document::count_parses(|| mutated.art_document());
    assert_eq!(reparses, 1);
    assert_eq!(reparsed.value(b"AddedSection", b"Key"), Some(&b"9"[..]));
    let (cached_again, reparses2) = Document::count_parses(|| mutated.art_document());
    assert_eq!(reparses2, 0, "replacement art document should be cached");
    assert_eq!(cached_again.value(b"AddedSection", b"Key"), Some(&b"9"[..]));
    // Same-length in-place byte edit (`Key=9` -> `Key=7`).
    let bytes = &mut mutated.art_file.as_mut().unwrap().bytes;
    let pos = bytes.iter().rposition(|&b| b == b'9').unwrap();
    bytes[pos] = b'7';
    let (same_len_doc, reparses3) = Document::count_parses(|| mutated.art_document());
    assert_eq!(reparses3, 1);
    assert_eq!(same_len_doc.value(b"AddedSection", b"Key"), Some(&b"7"[..]));
    let (_, reparses4) = Document::count_parses(|| mutated.art_document());
    assert_eq!(reparses4, 0, "same-length replacement should be cached");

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

/// spec: S-0001 claims 5 and 12. Conversion keeps the unterminated entry
/// under the import override. The renderer always uses default quirks.
#[test]
fn cached_art_uses_default_quirks_after_non_default_import() {
    let mut vfs = install(Some("[Last]\nx=1"));
    let mut options = ImportOptions::default();
    options.ini.ini_final_line_needs_newline = false;
    let imported = block_on(import(&mut vfs, &options));
    let art = imported.tree.get("art_sections").unwrap();
    assert_eq!(
        art.get("Last").unwrap().get("x").unwrap().as_str(),
        Some("1")
    );

    let (rendered, parses) = Document::count_parses(|| imported.art_document());
    assert_eq!(parses, 1);
    assert!(rendered.section(b"Last").is_none());
    let (cached, parses) = Document::count_parses(|| imported.art_document());
    assert_eq!(parses, 0);
    assert!(Arc::ptr_eq(&rendered, &cached));
}

/// spec: S-0001 claims 1 and 8. The high bit in a value matters even when
/// a simultaneous edit in the comment leaves the old fingerprint unchanged.
#[test]
fn cached_art_tracks_same_length_non_ascii_edits() {
    let mut vfs = install(Some("[T]\nX=12;......x\n"));
    let mut imported = block_on(import(&mut vfs, &ImportOptions::default()));
    let initial = imported.art_document();
    assert_eq!(initial.value(b"T", b"X"), Some(&b"12"[..]));
    let bytes = &mut imported.art_file.as_mut().unwrap().bytes;
    bytes[7] ^= 0x80;
    bytes[15] ^= 0x80;
    let updated = imported.art_document();
    assert_eq!(updated.value(b"T", b"X"), Some(&b"1\xb2"[..]));
    assert!(Arc::ptr_eq(&updated, &imported.art_document()));
}

/// spec: S-0001 claims 5 and 12, S-0005 claim 16. Checking `soundmd.ini`,
/// `evamd.ini` and `thememd.ini` uses `Document::has_section` (no full
/// `Document::parse`), including files whose first non-empty section lies
/// past the 4 KiB prefix probe and files ending without a trailing newline.
#[test]
fn required_databases_use_has_section_with_long_comment_fallback() {
    let long_comments = format!("{}\n[SoundList]\n0=Hit\n", ";".repeat(5000));
    let mut files = vec![
        (inputs::BASE_RULES, BASE.as_bytes().to_vec()),
        (inputs::ART, ART.as_bytes().to_vec()),
        ("soundmd.ini", long_comments.into_bytes()),
        ("evamd.ini", b"[DialogList]\n0=Ready".to_vec()),
        ("thememd.ini", b"[Themes]\n0=Main\n".to_vec()),
    ];
    let mount = |files: &[(&str, Vec<u8>)]| {
        let mut vfs = Vfs::default();
        block_on(
            vfs.mount_install(
                files
                    .iter()
                    .map(|(name, bytes)| PickedFile {
                        path: (*name).into(),
                        source: Rc::new(MemSource(bytes.clone())),
                    })
                    .collect(),
            ),
        );
        block_on(vfs.mount_startup(GameOptions {
            mod_layer: true,
            ..Default::default()
        }));
        vfs
    };

    // With ini_final_line_needs_newline=true (default), evamd.ini's only
    // entry is unterminated -> missing_databases reports only evamd.ini,
    // and only rulesmd.ini + artmd.ini are full-parsed (parses == 2).
    let mut vfs = mount(&files);
    let (imp, parses) =
        Document::count_parses(|| block_on(import(&mut vfs, &ImportOptions::default())));
    assert_eq!(parses, 2, "only base rules and artmd.ini are full-parsed");
    assert_eq!(imp.errors.len(), 1);
    assert!(imp.errors[0].starts_with("evamd.ini "), "{}", imp.errors[0]);

    // With ini_final_line_needs_newline=false, all 4 required databases pass.
    let mut opts = ImportOptions::default();
    opts.ini.ini_final_line_needs_newline = false;
    let mut vfs = mount(&files);
    let (imp, parses) = Document::count_parses(|| block_on(import(&mut vfs, &opts)));
    assert_eq!(parses, 2);
    assert!(imp.errors.is_empty(), "{:?}", imp.errors);

    // Replace soundmd.ini with >5 KiB of comments and only empty sections -> missing.
    files[2].1 = format!("{}\n[Empty]\nKey=\n", ";".repeat(5000)).into_bytes();
    let mut vfs = mount(&files);
    let (imp, parses) = Document::count_parses(|| block_on(import(&mut vfs, &opts)));
    assert_eq!(parses, 2);
    assert_eq!(imp.errors.len(), 1);
    assert!(
        imp.errors[0].starts_with("soundmd.ini "),
        "{}",
        imp.errors[0]
    );
}

fn art_archive(
    archive: Vec<u8>,
    rules: &str,
    reject_len: Option<usize>,
) -> (Vfs, Rc<CountingSource>) {
    let source = Rc::new(CountingSource {
        inner: MemSource(archive),
        reject_len,
        ..Default::default()
    });
    let mut vfs = Vfs::default();
    block_on(vfs.mount_install(vec![
        PickedFile {
            path: "ra2md.mix".into(),
            source: source.clone(),
        },
        PickedFile {
            path: inputs::BASE_RULES.into(),
            source: Rc::new(MemSource(rules.as_bytes().to_vec())),
        },
    ]));
    block_on(vfs.mount_startup(GameOptions {
        mod_layer: true,
        ..Default::default()
    }));
    source.reset();
    (vfs, source)
}

fn header_only_shp(frames: usize, height: u16) -> Vec<u8> {
    ShpWriter {
        width: 8,
        height,
        frames: vec![
            WriteFrame {
                x: 0,
                y: 0,
                image: IndexedImage::empty(),
                compression: 0,
            };
            frames
        ],
    }
    .write()
}

fn sprite_names(count: usize) -> BTreeSet<Vec<u8>> {
    (0..count)
        .map(|i| format!("sprite{i:03}.shp").into_bytes())
        .collect()
}

/// spec: S-0108 claim 5, S-0513 claim 46. Dense frame tables share reads.
/// A table straddling a window boundary needs only its missing suffix.
#[test]
fn dense_sprite_tables_are_read_once() {
    for (frames, count, max_reads) in [(200, 100, 6), (600, 100, 14), (600, 256, 32)] {
        let short = header_only_shp(frames, 14);
        let tall = header_only_shp(frames, 15);
        let names = sprite_names(count);
        // Interleave the two halves in the MIX body. With 256 sprites,
        // batching by name would separate every pair of neighbours.
        let archive = MixWriter {
            layout: WriteLayout::Plain,
            files: names
                .iter()
                .zip(names.iter().skip(count / 2))
                .flat_map(|(a, b)| {
                    [
                        (id_hash_bytes(a), short.clone()),
                        (id_hash_bytes(b), tall.clone()),
                    ]
                })
                .collect(),
        }
        .write();
        let (vfs, source) = art_archive(archive, BASE, None);
        let facts = block_on(load_sprite_facts(&vfs, names));
        assert_eq!(facts.len(), count);
        for (i, fact) in facts.values().enumerate() {
            let height = if i < count / 2 { 14 } else { 15 };
            assert_eq!(*fact, Some((frames as i32, height)));
        }
        let reads = source.reads.borrow();
        assert!(
            reads.len() <= max_reads,
            "{count} sprites of {frames} frames: {reads:?}"
        );
        assert_eq!(reads.iter().sum::<usize>(), count * short.len());
    }
}

/// spec: S-0005 claim 6, S-0513 claim 46 and F4. Both spellings resolve
/// to the same table and must share its prefix and any missing suffix.
#[test]
fn dense_sprite_tables_share_reads_across_case_aliases() {
    let mut files = Vec::new();
    let mut expected = BTreeMap::new();
    for (name, height) in sprite_names(32).into_iter().zip(14..) {
        files.push((id_hash_bytes(&name), header_only_shp(600, height)));
        let fact = Some((600, i32::from(height)));
        expected.insert(name.to_ascii_uppercase(), fact);
        expected.insert(name, fact);
    }
    let archive = MixWriter {
        layout: WriteLayout::Plain,
        files,
    }
    .write();
    let (vfs, source) = art_archive(archive, BASE, None);
    let facts = block_on(load_sprite_facts(&vfs, expected.keys().cloned().collect()));
    assert_eq!(facts, expected);
    // The 256 KiB cap yields two windows and one shared suffix per window.
    assert_eq!(source.reads.borrow().len(), 4);
    assert_eq!(source.bytes(), 32 * 14_408);
}

/// spec: S-0513 claim 46 and F4. Even a single frame with a short table
/// can incur the full cost of the adaptive adjacency exception.
#[test]
fn adaptive_sprite_reads_stop_at_large_files_and_window_boundaries() {
    const LIMIT: usize = 16 * 1024;
    const PROBE: usize = 1024;
    let raw = |width: u16, height: u16| {
        let pixels = vec![1; usize::from(width) * usize::from(height)];
        ShpWriter {
            width,
            height,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: IndexedImage::new(width.into(), height.into(), pixels).unwrap(),
                compression: 1,
            }],
        }
        .write()
    };
    let at = raw(112, 146);
    let over = raw(207, 79);
    assert_eq!(at.len(), LIMIT);
    assert_eq!(over.len(), LIMIT + 1);
    let check = |sprites: &[(&[u8], i32)], expected_reads: &[usize]| {
        let names = sprite_names(sprites.len());
        let archive = MixWriter {
            layout: WriteLayout::Plain,
            files: names
                .iter()
                .zip(sprites)
                .map(|(name, (body, _))| (id_hash_bytes(name), body.to_vec()))
                .collect(),
        }
        .write();
        let (vfs, source) = art_archive(archive, BASE, None);
        let facts = block_on(load_sprite_facts(&vfs, names.clone()));
        for (name, &(_, height)) in names.iter().zip(sprites) {
            assert_eq!(facts[name], Some((1, height)));
        }
        assert_eq!(source.reads.borrow().as_slice(), expected_reads);
    };
    let at = (at.as_slice(), 146);
    let over = (over.as_slice(), 79);
    // One read saves 15 calls at a cost of 15 gaps of 15 KiB each.
    let window = 15 * LIMIT + PROBE;
    check(&[at; 16], &[window]);
    check(&[at; 17], &[window, PROBE]);
    check(&[over; 16], &[PROBE; 16]);
    check(
        &[at, at, over, at, at],
        &[LIMIT + PROBE, PROBE, LIMIT + PROBE],
    );

    // The first speculative gap must never split a contiguous probe.
    let contiguous = raw(31, 32);
    check(&[at, (&contiguous, 32), over], &[LIMIT + 2 * PROBE]);
    // A later ordinary 1 KiB gap is cheap on its own, but the earlier
    // speculative gap already exceeds the aggregate allowance.
    let short = raw(32, 63);
    let short = (short.as_slice(), 63);
    check(&[short, over], &[3 * PROBE]);
    check(&[at, short, over], &[LIMIT + PROBE, PROBE]);
}

/// spec: S-0513 claim 46. Skip long pixel payloads, but still reject an
/// unsupported compression mode in the last frame beyond the first probe.
#[test]
fn sprite_headers_skip_large_payloads_and_validate_late_frames() {
    let mut sprite = ShpWriter {
        width: 16,
        height: 16,
        // Distinct frames keep the payload large even with a writer that
        // stores identical pixel data only once.
        frames: (0..600u16)
            .map(|frame| {
                let mut pixels = vec![1; 16 * 16];
                pixels[..2].copy_from_slice(&frame.to_le_bytes());
                WriteFrame {
                    x: 0,
                    y: 0,
                    image: IndexedImage::new(16, 16, pixels).unwrap(),
                    compression: 1,
                }
            })
            .collect(),
    };
    let valid = sprite.write();
    assert!(valid.len() > 16 * 1024);
    sprite.frames.last_mut().unwrap().compression = 4;
    let invalid = sprite.write();
    sprite.frames.truncate(40);
    let archive = MixWriter {
        layout: WriteLayout::Plain,
        files: vec![
            (id_hash("good.shp"), valid),
            (id_hash("bad.shp"), invalid),
            (id_hash("short.shp"), sprite.write()),
        ],
    }
    .write();
    let (vfs, source) = art_archive(archive, BASE, None);
    let names = BTreeSet::from([
        b"good.shp".to_vec(),
        b"bad.shp".to_vec(),
        b"short.shp".to_vec(),
    ]);
    let facts = block_on(load_sprite_facts(&vfs, names));
    assert_eq!(facts[b"good.shp".as_slice()], Some((600, 16)));
    assert_eq!(facts[b"bad.shp".as_slice()], None);
    assert_eq!(facts[b"short.shp".as_slice()], Some((40, 16)));
    assert_eq!(
        source.reads.borrow().iter().sum::<usize>(),
        2 * header_only_shp(600, 16).len() + 1024
    );
}

/// spec: S-0513 claim 46. One shared window covers the first 64 KiB of
/// 65 aliases of a table. Unbounded adaptive copies would exceed 4 MiB.
#[test]
fn overlapping_sprite_tables_bound_owned_prefixes_and_suffixes() {
    let names = sprite_names(128);
    let ids: Vec<_> = names.iter().map(|n| id_hash_bytes(n)).collect();
    let body = header_only_shp(5461, 14);
    assert_eq!(body.len(), 128 * 1024);
    let mut archive = overlapping_mix(&ids, &body);
    // Place 63 entries in successive 1 KiB blocks to span half the body.
    let (entries, _) = archive[10..].as_chunks_mut::<ENTRY_LEN>();
    for (i, entry) in entries.iter_mut().take(63).enumerate() {
        entry[4..8].copy_from_slice(&((i as u32 + 1) * 1024).to_le_bytes());
        entry[8..].copy_from_slice(&1024u32.to_le_bytes());
    }
    let (vfs, source) = art_archive(archive, BASE, None);
    let facts = block_on(load_sprite_facts(&vfs, names));
    assert_eq!(
        facts.values().filter(|v| **v == Some((5461, 14))).count(),
        65
    );
    // Each group of identical ranges costs one source read. The suffix
    // starts after at most 16 KiB per prefix and up to 18 tails fit in 2 MiB.
    let reads = source.reads.borrow();
    assert_eq!(reads[0], body.len() / 2);
    let tail = body.len() - 16 * 1024;
    assert_eq!(
        reads[1..],
        vec![tail; 65usize.div_ceil((2 * 1024 * 1024) / tail)]
    );
}

/// spec: S-0513 claim 46. Reject just the missing 3,784-byte table suffix.
/// Full reads of nine overlapping 1 MiB sprites must be split 4 + 4 + 1.
#[test]
fn failed_sprite_suffixes_retry_in_bounded_groups() {
    let names = sprite_names(9);
    let ids: Vec<_> = names.iter().map(|n| id_hash_bytes(n)).collect();
    let mut body = header_only_shp(200, 14);
    let tail = body.len() - 1024;
    body.resize(1024 * 1024, 0);
    let (vfs, source) = art_archive(overlapping_mix(&ids, &body), BASE, Some(tail));
    let facts = block_on(load_sprite_facts(&vfs, names));
    assert_eq!(facts.len(), 9);
    assert!(facts.values().all(|v| *v == Some((200, 14))));
    assert!(source.rejected.get() >= 9);
    assert_eq!(
        source
            .reads
            .borrow()
            .iter()
            .filter(|&&n| n == body.len())
            .count(),
        3
    );
}

/// spec: S-0007 claim 30, S-0317 claim 23. Nine distinct model names
/// reference one 1 MiB body. Each coalesced read identifies one batch of
/// owned copies, and validated section counts must survive between passes.
#[test]
fn overlapping_models_are_validated_in_bounded_groups() {
    let mut rules = String::from("[VoxelAnims]\n");
    let mut ids = Vec::new();
    for i in 0..9 {
        rules.push_str(&format!("{i}=Shard{i}\n"));
        ids.push(id_hash(&format!("Shard{i}.vxl")));
    }
    for i in 0..9 {
        rules.push_str(&format!("[Shard{i}]\nVoxelIndex=0\n"));
    }
    let model = synthetic_model();
    let mut body = VxlWriter { model: &model }.write();
    body.resize(1024 * 1024, 0);
    let (mut vfs, source) = art_archive(overlapping_mix(&ids, &body), &rules, None);
    let opts = ImportOptions {
        theater: Some(Theater::Temperate),
        ..Default::default()
    };
    let imported = block_on(import(&mut vfs, &opts));
    for i in 0..9 {
        assert_eq!(
            imported.arts[&(kinds::Kind::VoxelAnimations, i)].voxel_sections,
            Some(model.limbs.len())
        );
    }
    assert_eq!(source.reads.borrow().as_slice(), [body.len(); 3]);
}

/// spec: S-0005 claim 16, S-0513 claim 46. Rejected 4 KiB probes must
/// preserve database validation, sprite facts and the simulation hash.
#[test]
fn failed_probes_retry_full_files() {
    let header_only_200 = header_only_shp(200, 14);
    let big_shp = ShpWriter {
        width: 30,
        height: 22,
        frames: (0..6)
            .map(|frame| WriteFrame {
                x: 0,
                y: 0,
                image: IndexedImage::new(30, 22, vec![1 + frame; 30 * 22]).unwrap(),
                compression: 1,
            })
            .collect(),
    }
    .write();
    assert!(big_shp.len() > 4096);
    let rules_with_side = format!("{BASE}[Sides]\nS=C\n[Countries]\n0=C\n[C]\nSide=S\n");
    let sound_5k = format!("[SoundList]\n0=Hit\n{}\n", ";".repeat(5000)).into_bytes();
    let empty_side = MixWriter {
        layout: WriteLayout::Plain,
        files: Vec::new(),
    }
    .write();
    let run_with = |reject: Option<usize>| {
        let mut vfs = Vfs::default();
        let raw_files: Vec<(&str, Vec<u8>)> = vec![
            (inputs::BASE_RULES, rules_with_side.as_bytes().to_vec()),
            (inputs::ART, ART.as_bytes().to_vec()),
            ("soundmd.ini", sound_5k.clone()),
            ("evamd.ini", b"[DialogList]\n0=Ready\n".to_vec()),
            ("thememd.ini", b"[Themes]\n0=Main\n".to_vec()),
            ("sidec01.mix", empty_side.clone()),
            ("glow.shp", big_shp.clone()),
            ("rise.shp", header_only_200.clone()),
        ];
        let sources: Vec<Rc<CountingSource>> = raw_files
            .iter()
            .map(|(_, bytes)| {
                Rc::new(CountingSource {
                    inner: MemSource(bytes.clone()),
                    reject_len: reject,
                    ..Default::default()
                })
            })
            .collect();
        block_on(
            vfs.mount_install(
                raw_files
                    .into_iter()
                    .zip(sources.iter())
                    .map(|((name, _), src)| PickedFile {
                        path: name.into(),
                        source: src.clone(),
                    })
                    .collect(),
            ),
        );
        block_on(vfs.mount_startup(GameOptions {
            mod_layer: true,
            ..Default::default()
        }));
        let opts = ImportOptions {
            theater: Some(Theater::Temperate),
            ..Default::default()
        };
        let imp = block_on(import(&mut vfs, &opts));
        let res =
            glasnost_rules::resolve_ruleset(Some((imp.tree.clone(), imp.provenance.clone())), &[])
                .unwrap();
        let total_rejected: usize = sources.iter().map(|s| s.rejected.get()).sum();
        (imp, res.sim_rules_hash, total_rejected)
    };
    let (clean, clean_hash, clean_rejected) = run_with(None);
    let (faulted, faulted_hash, faulted_rejected) = run_with(Some(4096));
    assert_eq!(clean_rejected, 0);
    assert!(
        faulted_rejected >= 3,
        "expected 4096 B rejections on soundmd.ini + SHP probes, got {faulted_rejected}"
    );
    assert!(clean.errors.is_empty(), "{:?}", clean.errors);
    assert_eq!(faulted.errors, clean.errors);
    assert_eq!(faulted.arts, clean.arts);
    assert_eq!(faulted_hash, clean_hash);
    assert_eq!(
        faulted.arts[&(kinds::Kind::Animations, 0)].sprite_frames,
        Some(6)
    );
    assert_eq!(
        faulted.arts[&(kinds::Kind::Buildings, 0)].buildup_frames,
        Some(200)
    );
}
