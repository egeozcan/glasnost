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

mod feedback;
mod placement;
mod strikes;
mod support;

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
    let keys = [
        "ActiveAnim",
        "Trailer",
        "Anim",
        "OccupantAnim",
        "AnimList",
        "Explosion",
    ];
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

/// Check the takes after the bank's IMA compression. The attack must
/// line up with the shot or impact, with a quiet tail and variations on
/// repeat fire. Only the single global nuclear strike has one take.
// spec: S-0701 claims 14 and 21 (random sample selection and weapon reports)
#[test]
fn weapon_reports_and_impacts_have_distinct_takes_and_clean_edges() {
    let idx = Idx::parse(&files()["audio.idx"]).unwrap();
    let bag = &files()["audio.bag"];
    let sounds = ini("soundmd.ini");
    let mut heard = BTreeSet::new();
    let reports = rules::weapon_reports();
    let impacts = rules::impact_reports();
    assert!(impacts.is_disjoint(&reports) && !impacts.is_empty());
    let peak = |s: &[i16]| s.iter().map(|v| v.unsigned_abs()).max().unwrap_or(0);
    assert!(!reports.is_empty());
    for name in reports.into_iter().chain(impacts) {
        let keys = &sounds[name];
        let value = |key| keys.iter().find(|(k, _)| k == key).unwrap().1.as_str();
        let takes: Vec<_> = value("Sounds").split_whitespace().collect();
        if name == "BoomNuke" {
            assert_eq!(takes.len(), 1);
        } else {
            assert!(
                value("Control").split_whitespace().any(|c| c == "RANDOM"),
                "{name}"
            );
            assert!(takes.len() >= 2, "{name}");
        }
        for take in takes {
            let pcm = idx.find(take).unwrap().decode(bag).unwrap();
            assert_eq!(pcm.channels, 1, "{take}");
            let samples = pcm.samples;
            let ten_ms = pcm.sample_rate as usize / 100;
            let tail = samples.len() - ten_ms / 2;
            assert!(peak(&samples[..ten_ms]) > 8192, "late attack in {take}");
            assert!(peak(&samples[tail..]) < 512, "cut tail in {take}");
            assert!(peak(&samples) < 32767, "clipping in {take}");
            assert!(heard.insert(samples), "duplicate take {take}");
        }
    }
}

/// Stream the actual compressed tracks, including their final partial
/// blocks, through the same file-backed player as a native game.
// spec: S-0703 claims 1a, 2, 4, 5, 8 and 10 to 13 (track files, list order and screen tracks)
#[test]
fn every_theme_plays_in_stereo() {
    use glasnost_audio::{music::logical_ms, music_files::InstallMusic};
    use glasnost_fmt::wav::WavInfo;
    use glasnost_sim::rng::Rng;

    let music = pollster::block_on(InstallMusic::read(&mount())).unwrap();
    assert!(music.warnings.is_empty(), "{:?}", music.warnings);
    assert_eq!(music.present_count(), text::TUNES.len());
    let mut player = music.player();
    let mut rng = Rng::new(1);
    let mut at = 0;
    for (i, (file, title, battle)) in text::TUNES.into_iter().enumerate() {
        let entry = &music.db.entries[i];
        let name = format!("{file}.wav");
        assert_eq!(entry.file.as_ref(), Some(&name), "{title}");
        assert_eq!(entry.normal, battle, "{title}");
        assert_eq!(entry.repeat, !battle, "{title}");
        let wav = &files()[&name];
        let info = WavInfo::parse(wav).unwrap();
        let frames = info.frames(wav.len());
        let rate = info.sample_rate;
        assert_eq!(info.channels, 2, "{title}");
        let mut voice = match i {
            0 => player.main_menu(rate),
            1 => player.game_over(rate),
            2 => player.loading_track(rate),
            _ => {
                if at == 0 {
                    player.start_game(&[], None, None);
                }
                let picked = player.update(at, &mut rng, true, rate).unwrap();
                at += logical_ms(frames, rate);
                picked
            }
        }
        .unwrap_or_else(|| panic!("{title} did not start"));
        assert_eq!(player.playing(), Some(i), "{title}");

        let mut stereo_frames = 0;
        let mut out = [0; 8192];
        let samples = 2 * frames as usize;
        for start in (0..samples).step_by(out.len()) {
            let end = (start + out.len()).min(samples);
            let block = &mut out[..end - start];
            block.fill(0);
            voice.mix(block, 1 << 16);
            assert_eq!(voice.finished(), end == samples, "{title} at {start}");
            stereo_frames += block
                .as_chunks::<2>()
                .0
                .iter()
                .filter(|[l, r]| l.abs() > 500 && r.abs() > 500 && (l - r).abs() > 500)
                .count();
            // A quiet join even after ADPCM encoding.
            if start == 0 {
                assert_eq!(&block[..2], &[0, 0], "{title}");
            }
            if end == samples {
                assert!(
                    block[block.len() - 2..].iter().all(|v| v.abs() < 128),
                    "{title}"
                );
            }
        }
        // At least a second with audible, distinct signals on both sides.
        assert!(stereo_frames >= rate as usize, "{title}");
    }
}

/// A unit has distinct lines for its actions, all in the speech dictionary.
#[test]
fn every_line_can_be_spoken() {
    let mut heard = BTreeSet::new();
    for r in text::responses() {
        for &line in r.lines {
            assert!(heard.insert((r.unit, line)), "{} repeats {line}", r.unit);
            assert!(speech::sounds(line).is_ok(), "{line}");
        }
    }
    for &(_, line, _) in text::NEWS {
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

/// Read each sidebar picture back from the archives, including structures
/// and powers. Compare just the art above the captions and their shadows.
// spec: S-0007 claims 22 and 31, S-0103 claim 13
#[test]
fn unit_cameos() {
    let art = ini("artmd.ini");
    for id in rules::speakers() {
        assert!(art[&id].iter().any(|(k, _)| k == "Cameo"), "{id}");
    }
    let rules = ini("rulesmd.ini");
    let mut seen = BTreeSet::new();
    for (id, entries) in art.iter().chain(&rules) {
        let Some((_, icon)) = entries
            .iter()
            .find(|(k, _)| k == "Cameo" || k == "SidebarImage")
        else {
            continue;
        };
        let shp = Shp::parse(&files()[&format!("{}.shp", icon.to_lowercase())]).unwrap();
        assert_eq!(
            (shp.width, shp.height, shp.frames.len()),
            (60, 48, 1),
            "{id}"
        );
        let image = shp.decode_on_canvas(0).unwrap();
        assert!(!image.pixels().contains(&0), "{id} has a hole in its icon");
        let art = &image.pixels()[..60 * 31];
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

/// Check the finished sprites, after trimming and decoding on the
/// shared canvas. The tail of a tracer must trail the direction of
/// flight. Sprite indices turn the opposite way to muzzle indices.
// spec: S-0306 claims 28 and 29, S-0301 claim 20 and F7
#[test]
fn flying_sprites_keep_their_heads_and_tails() {
    for (name, turns) in rules::SHOTS {
        let file = &files()[&format!("{}.shp", name.to_lowercase())];
        let shot = Shp::parse(file).unwrap();
        assert_eq!(shot.frames.len(), if turns { 32 } else { 4 }, "{name}");
        for i in 0..shot.frames.len() {
            let picture = shot.decode_on_canvas(i).unwrap();
            let pixels = picture.pixels();
            let w = picture.width() as usize;
            let h = picture.height() as usize;
            let mut ink = 0;
            let (mut x, mut y) = (0, 0);
            for (p, &colour) in pixels.iter().enumerate().filter(|(_, c)| **c != 0) {
                let (u, v) = (p % w, p / w);
                assert!(
                    u > 0 && u + 1 < w && v > 0 && v + 1 < h,
                    "{name} {i} clipped at {u},{v} (index {colour})"
                );
                x += (2 * u + 1) as i32 - w as i32;
                y += (2 * v + 1) as i32 - h as i32;
                ink += 1;
            }
            assert!(ink >= 4, "{name} {i} disappeared");
            if matches!(name, "PRPULSE" | "PRTRAC" | "PRBOLT") && i % 8 == 0 {
                let tail = [y, x, -y, -x][i / 8];
                assert!(tail > 0, "{name} frame {i} facing backwards");
            }
        }
    }

    for name in ["prfurn.shp", "prfurd.shp"] {
        let rocket = Shp::parse(&files()[name])
            .unwrap()
            .decode_on_canvas(0)
            .unwrap();
        let pixels = rocket.pixels();
        let quarter = pixels.len() / 4;
        assert!(
            pixels[..quarter].iter().any(|&p| p != 0),
            "{name} top missing"
        );
        assert!(
            pixels[3 * quarter..].iter().any(|&p| p != 0),
            "{name} bottom missing"
        );
    }
}

/// Every occupiable civilian building provides distinct fortified occupied
/// frames (frames 2 and 3) with visible garrisoning player colour.
// spec: S-0103 Constants (player colour), S-0108 claim 2 (occupiable body frames 2·[occupied] + [hurt])
#[test]
fn garrisoned_buildings_show_player_colour_and_fortifications() {
    let rules = ini("rulesmd.ini");
    let paint = palette::HOUSE..palette::HOUSE + 16;

    for (c, id) in rules::CIVILS {
        let can_occupy = rules[id]
            .iter()
            .any(|(k, v)| k == "CanBeOccupied" && v.eq_ignore_ascii_case("yes"));
        assert_eq!(
            c.occupiable(),
            can_occupy,
            "{id}: Civil::occupiable() disagrees with rulesmd.ini"
        );
        if !can_occupy {
            continue;
        }
        let file = format!("{}.shp", id.to_lowercase());
        let shp = Shp::parse(&files()[&file]).unwrap();
        assert_eq!(shp.frames.len(), 8, "{id}");
        let f0 = shp.decode_on_canvas(0).unwrap();
        let f1 = shp.decode_on_canvas(1).unwrap();
        let f2 = shp.decode_on_canvas(2).unwrap();
        let f3 = shp.decode_on_canvas(3).unwrap();

        let house_px = |img: &glasnost_fmt::image::IndexedImage| {
            img.pixels().iter().filter(|p| paint.contains(p)).count()
        };
        let diff_px = |a: &glasnost_fmt::image::IndexedImage,
                       b: &glasnost_fmt::image::IndexedImage| {
            a.pixels()
                .iter()
                .zip(b.pixels())
                .filter(|(x, y)| x != y)
                .count()
        };

        assert_eq!(house_px(&f0), 0, "{id} frame 0 should be neutral");
        assert!(
            house_px(&f2) >= 45,
            "{id} frame 2 has only {} house-colour pixels",
            house_px(&f2)
        );
        assert!(
            house_px(&f3) >= 20,
            "{id} frame 3 has only {} house-colour pixels",
            house_px(&f3)
        );
        assert!(
            diff_px(&f0, &f2) >= 150,
            "{id} frame 2 differs from frame 0 by only {} pixels",
            diff_px(&f0, &f2)
        );
        assert!(
            diff_px(&f1, &f3) >= 75,
            "{id} frame 3 differs from frame 1 by only {} pixels",
            diff_px(&f1, &f3)
        );
        assert!(
            diff_px(&f2, &f3) >= 75,
            "{id} frame 3 differs from frame 2 by only {} pixels",
            diff_px(&f2, &f3)
        );
    }
}
