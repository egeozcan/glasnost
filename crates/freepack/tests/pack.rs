//! The whole pack, read back by the importer the game uses.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

use glasnost_convert::{Import, ImportOptions, import, kinds::Kind};
use glasnost_fmt::{csf::Csf, hva::Hva, idx::Idx, shp::Shp, vpl::Vpl, vxl::Vxl};
use glasnost_freepack::pack::{Archives, build, save};
use glasnost_freepack::{maps, palette, rules, speech, text, voxels};
use glasnost_render::voxel::{self, VoxelModel, VoxelQuirks};
use glasnost_vfs::source::FileSource;
use glasnost_vfs::theater::Theater;
use glasnost_vfs::{GameOptions, MountOptions, PickedFile, Vfs};

/// The pack, made once for all tests: it takes minutes.
fn made() -> &'static Archives {
    static MADE: OnceLock<Archives> = OnceLock::new();
    MADE.get_or_init(build)
}

/// The pack, written once into the test's own folder.
fn pack() -> &'static Path {
    static DIR: OnceLock<PathBuf> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("free-pack");
        save(made(), &dir).unwrap();
        dir
    })
}

/// The files of all archives by lower-case name.
fn files() -> &'static BTreeMap<String, Vec<u8>> {
    static FILES: OnceLock<BTreeMap<String, Vec<u8>>> = OnceLock::new();
    FILES.get_or_init(|| {
        made()
            .values()
            .flatten()
            .map(|(n, b)| (n.to_lowercase(), b.clone()))
            .collect()
    })
}

/// The sections of a settings file with their keys.
fn ini(name: &str) -> BTreeMap<String, Vec<(String, String)>> {
    let text = String::from_utf8(files()[name].clone()).unwrap();
    let mut out: BTreeMap<String, Vec<(String, String)>> = BTreeMap::new();
    let mut section = String::new();
    for line in text.lines() {
        let line = line.split(';').next().unwrap_or("").trim();
        if let Some(s) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
            assert!(!out.contains_key(s), "{name}: [{s}] stands twice");
            section = s.to_owned();
            out.insert(section.clone(), Vec::new());
        } else if let Some((k, v)) = line.split_once('=') {
            out.get_mut(&section)
                .unwrap()
                .push((k.trim().to_owned(), v.trim().to_owned()));
        }
    }
    out
}

fn mount() -> Vfs {
    let mut picked: Vec<_> = std::fs::read_dir(pack())
        .unwrap()
        .map(|e| e.unwrap())
        .filter(|e| e.path().extension().is_some_and(|x| x == "mix"))
        .map(|e| PickedFile {
            path: e.file_name().to_string_lossy().into_owned(),
            source: Rc::new(FileSource::open(&e.path()).unwrap()),
        })
        .collect();
    picked.sort_by(|a, b| a.path.cmp(&b.path));
    let mut vfs = Vfs::new(Default::default(), MountOptions::default());
    pollster::block_on(async {
        let mounted = vfs.mount_install(picked).await;
        assert!(mounted.failed.is_empty(), "an archive does not mount");
        vfs.mount_startup(GameOptions::default()).await;
    });
    vfs
}

fn imported(theater: Theater) -> Import {
    let options = ImportOptions {
        theater: Some(theater),
        ..Default::default()
    };
    pollster::block_on(import(&mut mount(), &options))
}

/// Every theater imports without an error or a warning, and every type that
/// is drawn has its picture and, where it can be built, its icon.
#[test]
fn imports_cleanly() {
    let mut faults = Vec::new();
    for theater in [
        Theater::Temperate,
        Theater::Snow,
        Theater::Urban,
        Theater::Desert,
        Theater::NewUrban,
        Theater::Lunar,
    ] {
        let game = imported(theater);
        faults.extend(game.errors.iter().map(|e| format!("error: {e}")));
        faults.extend(
            game.warnings
                .iter()
                .map(|w| format!("{}:{}: {}", w.file, w.line, w.message)),
        );
        for ((kind, i), art) in &game.arts {
            let name =
                String::from_utf8_lossy(&game.outcome.registries[kind][*i].name).into_owned();
            // Unused overlay places are empty on purpose.
            if name.starts_with("BLANK") {
                continue;
            }
            // A beam has no picture of its own.
            for n in art
                .notes
                .iter()
                .filter(|n| !n.starts_with("invisible projectile"))
            {
                faults.push(format!("{theater:?} {kind:?} {name}: {n}"));
            }
            let drawn = matches!(
                kind,
                Kind::Buildings
                    | Kind::Vehicles
                    | Kind::Infantry
                    | Kind::Aircraft
                    | Kind::Animations
                    | Kind::TerrainObjects
                    | Kind::Smudges
            );
            if drawn && art.sprite.is_none() && art.voxels.is_empty() {
                faults.push(format!("{theater:?} {kind:?} {name}: no picture"));
            }
        }
    }
    faults.sort();
    faults.dedup();
    assert!(
        faults.is_empty(),
        "{} faults:\n{}",
        faults.len(),
        faults.join("\n")
    );
}

/// Every animation that a setting names is in the list of animations;
/// otherwise the game leaves it out without a word.
// spec: S-0108 claim 11 (what an unknown name starts is left open there; the engine starts nothing)
#[test]
fn every_named_animation_is_listed() {
    let rules = ini("rulesmd.ini");
    let known: BTreeSet<&str> = rules["Animations"].iter().map(|k| k.1.as_str()).collect();
    let keys = ["ActiveAnim", "Trailer", "Anim", "AnimList", "Explosion"];
    let art = ini("artmd.ini");
    let (mut named, mut lost) = (0, Vec::new());
    // The crates' section has a kind of crate called `Explosion`.
    let sections = rules.iter().chain(&art).filter(|s| s.0 != "Powerups");
    for (section, entries) in sections {
        for (key, value) in entries.iter().filter(|e| keys.contains(&e.0.as_str())) {
            for name in value.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                named += 1;
                if !known.contains(name) {
                    lost.push(format!("[{section}] {key}={name}"));
                }
            }
        }
    }
    assert!(named > 100, "only {named} names found");
    assert!(lost.is_empty(), "{lost:#?}");
}

/// Every sound a type names is in the sound list, and every sample the
/// lists name is in the sound bank and can be heard.
#[test]
fn every_named_sound_plays() {
    let idx = Idx::parse(&files()["audio.idx"]).unwrap();
    let bag = &files()["audio.bag"];
    let heard = |name: &str| {
        idx.find(name)
            .is_some_and(|e| e.decode(bag).unwrap().samples.iter().any(|s| s.abs() > 500))
    };
    let sounds = ini("soundmd.ini");
    let mut faults = BTreeSet::new();
    for (name, keys) in &sounds {
        for (_, v) in keys.iter().filter(|k| k.0 == "Sounds") {
            for s in v.split_whitespace() {
                if !heard(s) {
                    faults.insert(format!("{name}: no sample {s}"));
                }
            }
        }
    }
    for (name, keys) in ini("evamd.ini") {
        for (k, v) in keys {
            if ["Allied", "Russian", "Yuri"].contains(&k.as_str()) && !heard(&v) {
                faults.insert(format!("{name}: no sample {v}"));
            }
        }
    }
    let is_sound = |k: &str| {
        k == "Report" || k.ends_with("Sound") || k.starts_with("Voice") || k == "StartSound"
    };
    for file in ["rulesmd.ini", "artmd.ini"] {
        for (section, keys) in ini(file) {
            for (k, v) in keys.iter().filter(|k| is_sound(&k.0) && !k.1.is_empty()) {
                for s in v.split(',').filter(|s| *s != "none") {
                    if !sounds.contains_key(s.trim()) {
                        faults.insert(format!("{file} [{section}] {k}: no sound {s}"));
                    }
                }
            }
        }
    }
    assert!(faults.is_empty(), "{faults:#?}");
}

/// Every word of every line is in the speech dictionary.
#[test]
fn every_line_can_be_spoken() {
    let lines = text::LINES.iter().flat_map(|l| l.1);
    for line in lines.chain(text::NEWS.iter().map(|n| n.1)) {
        assert!(speech::sounds(line).is_ok(), "{line}");
    }
}

/// Every name a type shows is in the string table.
#[test]
fn every_label_has_a_text() {
    let table = Csf::parse(&files()["ra2md.csf"]).unwrap();
    let known: BTreeSet<String> = table
        .labels
        .iter()
        .map(|l| String::from_utf8_lossy(&l.name).to_lowercase())
        .collect();
    for (section, keys) in ini("rulesmd.ini") {
        for (_, v) in keys.iter().filter(|k| k.0 == "UIName") {
            assert!(known.contains(&v.to_lowercase()), "[{section}] {v}");
        }
    }
}

/// Every map gives each start as much ore and gems nearby, and
/// nothing stands in water or on a slope.
#[test]
fn maps_are_fair() {
    for plan in maps::MAPS {
        let field = plan.field();
        assert!(field.dry(), "{}: something stands in water", plan.name);
        let near = field.riches(18);
        assert_eq!(near.len(), field.starts.len());
        assert!(near[0] > 0, "{}: a start without ore", plan.name);
        // Slopes and shores lie a cell apart in mirrored corners.
        let (low, high) = (near.iter().min().unwrap(), near.iter().max().unwrap());
        assert!(low * 100 >= high * 95, "{}: {near:?}", plan.name);
    }
}

/// Check the actual sidebar image named by each mobile unit, including
/// aircraft. Compare the artwork above the captions, so changing only the
/// name on a recycled picture cannot pass the test.
#[test]
fn unit_cameos() {
    let art = ini("artmd.ini");
    let mut seen = BTreeSet::new();
    for id in rules::speakers() {
        let (_, icon) = art[&id].iter().find(|(k, _)| k == "Cameo").unwrap();
        let shp = Shp::parse(&files()[&format!("{}.shp", icon.to_lowercase())]).unwrap();
        assert_eq!(
            (shp.width, shp.height, shp.frames.len()),
            (60, 48, 1),
            "{id}"
        );
        let image = shp.decode_on_canvas(0).unwrap();
        assert!(!image.pixels().contains(&0), "{id} has a hole in its icon");
        let art = &image.pixels()[..60 * 34];
        assert!(seen.insert(art.to_vec()), "{id} reuses an icon");
    }
}

/// Check the visible paint, not just its presence somewhere inside the
/// model. Each hull must show it even when its turret is turned away.
// spec: S-0103 Constants (player colour), S-0105 (voxel drawing), S-0107 (ready sequence)
#[test]
fn unit_colours() {
    let quirks = VoxelQuirks::default();
    let lighting = Vpl::parse(&files()["voxels.vpl"]).unwrap();
    let check = |pixels: &[u8], id: &str, facing: usize| {
        let paint = palette::HOUSE..palette::HOUSE + 16;
        let painted = pixels.iter().filter(|p| paint.contains(p)).count();
        let area = pixels.iter().filter(|&&c| c > palette::SHADOW).count();
        // A patch large enough to spot at playing size, even in profile.
        assert!(
            painted >= 8 && painted * 25 >= area,
            "{id} facing {facing}: only {painted} of {area} pixels in player colour"
        );
    };
    for id in rules::speakers() {
        let file = id.to_lowercase();
        if let Some(bytes) = files().get(&format!("{file}.vxl")) {
            let hull = Vxl::parse(bytes).unwrap();
            let motion = Hva::parse(&files()[&format!("{file}.hva")]).unwrap();
            let model = VoxelModel::new(&hull, Some(&motion), &quirks);
            for facing in 0..32 {
                let angle = facing as u16 * 2048;
                let pose = voxel::vehicle_parts(angle, angle, 0, 16384, &quirks);
                let image = voxel::draw_model(
                    &model,
                    facing as u32,
                    &pose.body,
                    Some(&lighting),
                    false,
                    &quirks,
                )
                .unwrap();
                check(&image.pixels, &id, facing);
            }
        } else {
            let shp = Shp::parse(&files()[&format!("{file}.shp")]).unwrap();
            for facing in 0..8 {
                let pose = shp.decode_on_canvas(facing).unwrap();
                check(pose.pixels(), &id, facing);
            }
        }
    }
}

/// Keep the wake beneath the hull and the shadow on the water.
// spec: S-0102 claim 3 (surface layer), S-0105 claim 30 (shadow footprint)
#[test]
fn ships_meet_the_waterline() {
    let art = ini("artmd.ini");
    let layer = art["WAKE"].iter().find(|(k, _)| k == "Layer").unwrap();
    assert!(layer.1.eq_ignore_ascii_case("surface"));
    for id in rules::speakers().into_iter().filter(|id| rules::naval(id)) {
        let model = Vxl::parse(&files()[&format!("{}.vxl", id.to_lowercase())]).unwrap();
        let shade = &model.limbs[voxels::SHADOW_SECTION];
        assert!(shade.voxels.is_empty(), "{id}");
        assert!(shade.columns.iter().any(Option::is_some), "{id}");
        assert_eq!(shade.min[2].get(), 0.0, "{id}");
    }
}

/// The three sides share no picture, voice, weapon or unit name.
#[test]
fn sides_are_distinct() {
    let rules = ini("rulesmd.ini");
    let mut owner: BTreeMap<String, String> = BTreeMap::new();
    for list in ["InfantryTypes", "VehicleTypes", "AircraftTypes"] {
        for (_, id) in &rules[list] {
            let side = &id[..2];
            if side == "CV" {
                continue;
            }
            for (k, v) in &rules[id] {
                if ["Name", "Primary", "VoiceSelect", "VoiceMove", "VoiceAttack"]
                    .contains(&k.as_str())
                {
                    let first = owner
                        .entry(format!("{k}={v}"))
                        .or_insert_with(|| side.to_owned());
                    assert_eq!(first, side, "{id} shares {k}={v} with another side");
                }
            }
        }
    }
}

/// Exercise the same archive search and decoder as the client. A map that
/// only works as an in-memory Field is not playable.
#[test]
fn full_lobbies_load_from_the_map_archive() {
    use glasnost_convert::{find::find_maps, game::load};
    use glasnost_rules::layers::Layers;
    use glasnost_sim::{econ::setup, load::new_game, rules::SimRules};
    use std::sync::Arc;

    let mut vfs = mount();
    let mut expected: BTreeMap<_, _> = maps::MAPS.iter().map(|plan| (plan.name, plan)).collect();
    assert_eq!(expected.len(), maps::MAPS.len());
    pollster::block_on(async {
        for entry in find_maps(&vfs).await {
            let name = &entry.name;
            let plan = expected
                .remove(name.as_str())
                .expect("unexpected or repeated map");
            assert!(entry.multiplayer, "{name}");
            let bytes = vfs.read(&entry.file).await.unwrap();
            let game = load(&mut vfs, bytes, name.clone(), Layers::PLAY_FIXES).await;
            assert!(game.problems.is_empty(), "{name}: {:?}", game.problems);
            assert!(
                game.map_warnings.is_empty(),
                "{name}: {:?}",
                game.map_warnings
            );
            assert!(game.map.preview.is_some(), "{name}: no preview");
            let resolved = game.resolved.unwrap();
            let rules = Arc::new(SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash));
            let starts = plan.field().starts;
            let players: Vec<_> = (0..starts.len())
                .map(|i| setup::Player {
                    name: format!("P{i}"),
                    country: glasnost_freepack::rules::SIDES[i % 3].3[0].into(),
                    start: Some(i as u32),
                    ..Default::default()
                })
                .collect();
            let lobby = setup::skirmish(&rules, &players, Default::default(), 0, 0);
            let world = new_game(rules, &game.map, Arc::new(game.tiles.unwrap()), &lobby)
                .unwrap_or_else(|e| panic!("{name}: {e:?}"));
            for (i, (x, y)) in starts.into_iter().enumerate() {
                let c = world.houses[i].base.start.expect("missing base");
                assert_eq!((c.x, c.y), (x, y), "{name} start {i}");
                assert!(world.cells.usable(c), "{name} start {i}");
            }
        }
    });
    assert!(expected.is_empty(), "missing maps: {:?}", expected.keys());
}
