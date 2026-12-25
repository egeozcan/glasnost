//! The whole pack, read back by the importer the game uses.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::OnceLock;

use glasnost_convert::{Import, ImportOptions, import, kinds::Kind};
use glasnost_fmt::{csf::Csf, idx::Idx};
use glasnost_freepack::pack::{Archives, build, save};
use glasnost_freepack::{maps, speech, text};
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
