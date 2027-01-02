//! Opt-in end-to-end checks with either installed pack. Keep all data local.
//! Only the Free Pack can produce pictures, on explicit request.
#![cfg(not(target_arch = "wasm32"))]

use std::collections::{BTreeSet, VecDeque};

use glasnost_app::game::{
    client::{Client, Job, run_job},
    play::Button,
    session::{MapSource, Session, content_hash},
};
use glasnost_map::{CellXY, terrain::land};
use glasnost_mapgen::{Pack, Recipe, THEATERS, generators};
use glasnost_rules::sim::{LocomotionClass, MovementZone};
use glasnost_sim::{
    econ::{deploy, placement, resource},
    passability, regions,
    targeting::Modifiers,
};
use glasnost_ui::{
    geom::{Point, Rect},
    mapgen::GenHit,
    menu::MenuHit,
    setup::{Flag, SetupHit, SlotKind},
};

fn settle(c: &mut Client) {
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(run_job(job)));
    }
    c.update(0);
    let _ = c.frame();
}

fn click(c: &mut Client, rect: Rect) {
    let r = c.ui_scale().rect(rect);
    let p = Point::new(r.x + r.w / 2, r.y + r.h / 2);
    c.pointer_down(Button::Left, p);
    c.pointer_up(Button::Left, p, Modifiers::default());
}
fn press(c: &mut Client, hit: SetupHit) {
    let r = c
        .setup_targets
        .rect_of(&hit)
        .unwrap_or_else(|| panic!("missing {hit:?}"));
    click(c, r);
    if !matches!(c.job, Some(Job::Start { .. })) {
        settle(c);
    }
}

fn mounted() -> (Client, Pack) {
    let dir = std::env::var_os("GLASNOST_GAME_DIR").expect("set GLASNOST_GAME_DIR");
    let mut c = Client::new();
    c.resize((960, 600));
    c.begin_job(Job::Folder(dir.into()));
    settle(&mut c);
    let i = c.install.as_mut().expect("install could not be prepared");
    i.music = None;
    let pack = Pack::from_countries(&i.setup.countries);
    let r = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(&mut c, r);
    settle(&mut c);
    (c, pack)
}

fn shot(c: &mut Client, pack: Pack, filename: &str) {
    if pack == Pack::Free
        && let Some(dir) = std::env::var_os("GLASNOST_SHOT_DIR")
    {
        let rgba = c.frame_rgba();
        let image = glasnost_app::mapview::png::png(c.size.0 as u32, c.size.1 as u32, &rgba);
        std::fs::write(
            std::path::Path::new(&dir).join(format!("{filename}.png")),
            image,
        )
        .unwrap();
    }
}

fn playable(session: &Session, r: Recipe, design: &str) {
    let w = &session.play.game.world;
    let map = &session.loaded.map;
    assert_eq!(w.tick, 0);
    assert_eq!(map.theater, r.theater);
    assert_eq!(map.footprint.width, r.size);
    let starts: Vec<_> = (0..r.players)
        .map(|i| {
            let (x, y) = map.waypoints[&u16::from(i)];
            CellXY::new(i32::from(x), i32::from(y))
        })
        .collect();
    let homes: BTreeSet<_> = w.houses.iter().filter_map(|h| h.base.start).collect();
    assert_eq!(homes, starts.iter().copied().collect());
    let mut seen = BTreeSet::from([starts[0]]);
    let mut queue = VecDeque::from([starts[0]]);
    while let Some(p) = queue.pop_front() {
        for (x, y) in [(0, 1), (0, -1), (1, 0), (-1, 0)] {
            let q = CellXY::new(p.x + x, p.y + y);
            if !seen.contains(&q)
                && w.cells.usable(q)
                && [LocomotionClass::Foot, LocomotionClass::Track]
                    .into_iter()
                    .all(|class| {
                        passability::enterable_by_class(
                            w.rules(),
                            w,
                            q,
                            Some(class),
                            MovementZone::Normal,
                            false,
                        )
                    })
            {
                seen.insert(q);
                queue.push_back(q);
            }
        }
    }

    let gems = seen
        .iter()
        .filter(|&&p| {
            matches!(resource::resource_at(w, p), Some((1, _))) && resource::worth(w, p) > 0
        })
        .count();
    assert!(gems >= 9, "missing accessible gems on {design}");
    let symmetric = matches!(design, "Switchyard" | "Tidal Loom");
    let transform = |p: CellXY| match design {
        "Switchyard" => CellXY::new(p.y, p.x),
        "Tidal Loom" if r.players == 2 => CellXY::new(2 * r.size - p.x, 2 * r.size - p.y),
        "Tidal Loom" => CellXY::new(2 * r.size - p.y, p.x),
        _ => unreachable!(),
    };
    for &p in &starts {
        assert!(seen.contains(&p));
        assert!(regions::same_region_read(
            w,
            MovementZone::Normal,
            starts[0],
            false,
            p,
            false
        ));
        let mut ore = 0;
        for dy in -24_i32..=24 {
            for dx in -24_i32..=24 {
                let q = CellXY::new(p.x + dx, p.y + dy);
                if dx.abs() <= 5 && dy.abs() <= 5 {
                    let cell = w.cells.cell(q).unwrap();
                    assert!(cell.slope == 0 && cell.land == land::CLEAR && seen.contains(&q));
                }
                if dx.abs() + dy.abs() <= 24
                    && seen.contains(&q)
                    && resource::resource_at(w, q) == Some((0, resource::TOP_STAGE))
                    && resource::worth(w, q) > 0
                {
                    ore += 1;
                }
            }
        }
        assert!(ore >= 49, "missing home ore");
        if symmetric {
            assert!(starts.contains(&transform(p)));
        }
    }
    if symmetric {
        for p in map.footprint.visiting_order(false) {
            let q = transform(p);
            // spec: S-0009 claim 4. Only the outside half-row of sea
            // can rotate out of bounds on the staggered grid.
            if w.cells.usable(p) && !w.cells.usable(q) {
                assert_eq!(p.x + p.y, 3 * r.size - 8);
                assert_eq!(w.cells.cell(p).unwrap().land, land::WATER);
                assert_eq!(design, "Tidal Loom");
            }
            if !map.footprint.is_legal(q) {
                continue;
            }
            let a = w.cells.cell(p).unwrap();
            let b = w.cells.cell(q).unwrap();
            assert!(
                a.land == b.land && a.slope == b.slope && a.level == b.level,
                "asymmetric terrain at {p:?}"
            );
            assert!(resource::resource_at(w, p) == resource::resource_at(w, q));
            assert_eq!(resource::worth(w, p), resource::worth(w, q));
        }
    }
    let mut yards = 0;
    for o in w.objects.values().filter(|o| o.on_map) {
        if let Some(b) = deploy::deploys_into(w, o.kind, o.type_index)
            && w.rules().buildings[b as usize]
                .raw
                .construction_yard
                .unwrap_or(false)
        {
            let anchor = deploy::anchor(o.pos.cell(), placement::place_type(w, b).size);
            assert!(deploy::fits(w, o.id, b, anchor), "cannot deploy");
            yards += 1;
        }
    }
    assert_eq!(yards, usize::from(r.players));
}

#[test]
#[ignore = "set GLASNOST_GAME_DIR to either installed pack"]
fn preview_to_match() {
    let (mut c, pack) = mounted();
    let (count, hashes) = c
        .install
        .as_ref()
        .map(|i| (i.maps.len(), i.map_hashes.clone()))
        .unwrap();
    let start_seed = c.next_seed;
    press(&mut c, SetupHit::OpenMaps);
    shot(&mut c, pack, "picker");
    press(&mut c, SetupHit::Generate(GenHit::Open));
    shot(&mut c, pack, "generator");
    for &(w, h) in &[(640, 480), (390, 844), (844, 390), (320, 480)] {
        c.resize((w, h));
        settle(&mut c);
        shot(&mut c, pack, &format!("generator-{w}"));
    }
    c.resize((960, 600));
    settle(&mut c);
    press(&mut c, SetupHit::Generate(GenHit::Size(1)));
    press(&mut c, SetupHit::Generate(GenHit::Starts(1)));
    assert!(
        c.setup_targets
            .rect_of(&SetupHit::Generate(GenHit::Use))
            .is_none()
    );
    press(&mut c, SetupHit::Generate(GenHit::Preview));
    shot(&mut c, pack, "generator-large");
    press(&mut c, SetupHit::Generate(GenHit::Use));
    assert_eq!(c.shell.setup.as_ref().unwrap().map, count);
    let install = c.install.as_ref().unwrap();
    assert_eq!(install.maps.len(), count);
    assert!(install.map_hashes == hashes);
    assert_eq!(c.next_seed, start_seed);
    {
        let s = c.shell.setup.as_mut().unwrap();
        s.flags[Flag::Crates as usize] = false;
        s.units = 0;
        for (i, p) in s.slots.iter_mut().enumerate() {
            if i > 0 {
                p.kind = SlotKind::Ai;
            }
            p.start = Some(i as u32);
        }
    }
    settle(&mut c);
    shot(&mut c, pack, "use-map");
    press(&mut c, SetupHit::Start_);
    let Some(Job::Start {
        file: MapSource::Generated(bytes),
        seed,
        ..
    }) = &c.job
    else {
        panic!("no generated map")
    };
    let expected = content_hash(bytes);
    assert_eq!(*seed, start_seed);
    let job = c.job.take().unwrap();
    c.done(pollster::block_on(run_job(job)));
    let s = c.session.as_mut().expect("load failed");
    assert_eq!(s.map_id, expected);
    if pack == Pack::Free {
        eprintln!("Free Pack map id {}", s.map_id);
    }
    playable(
        s,
        Recipe {
            pack,
            players: 8,
            seed: 42,
            size: 104,
            theater: THEATERS[0],
        },
        generators(pack)[0].name,
    );
    for _ in 0..15 {
        s.step();
    }
    assert!(s.play.game.world.tick >= 15);
    shot(&mut c, pack, "match");
}

#[test]
#[ignore = "set GLASNOST_GAME_DIR to either installed pack"]
fn landscapes_after_terrain_and_region_passes() {
    use glasnost_app::game::client::Done;
    use glasnost_mapgen::{Palette, generate};
    use glasnost_ui::setup::{MapEntry, Setup};
    let (c, pack) = mounted();
    let install = c.install.as_ref().unwrap();
    let mount = c.vfs.as_ref().unwrap();
    let mut n = 0;
    for theater in THEATERS {
        let palette = pollster::block_on(Palette::load(&mut mount.clone(), theater)).unwrap();
        for (index, g) in generators(pack).into_iter().enumerate() {
            for players in [2, 4, 8] {
                if index >= 2 && players != 8 {
                    continue;
                }
                let size = if players == 8 { 104 } else { 80 };
                let r = Recipe {
                    pack,
                    theater,
                    players,
                    size,
                    seed: if players == 2 { 0 } else { u32::MAX },
                };
                let bytes = generate(r, g.source, &palette).unwrap();
                let expected = content_hash(&bytes);
                let mut s = Setup::new(&install.setup);
                s.flags[Flag::Crates as usize] = false;
                s.units = 0;
                for (i, p) in s.slots[..usize::from(players)].iter_mut().enumerate() {
                    p.kind = SlotKind::Ai;
                    p.start = Some(i as u32);
                }
                let lobby = s
                    .lobby(
                        &install.setup,
                        &[MapEntry {
                            label: g.name.into(),
                            starts: players.into(),
                        }],
                    )
                    .unwrap();
                let job = Job::Start {
                    package_art: glasnost_app::game::mod_package::ArtLayers::default(),
                    presentation: Default::default(),
                    vfs: mount.clone(),
                    rule_files: Default::default(),
                    file: MapSource::Generated(bytes),
                    lobby,
                    offered: install.setup.countries.clone(),
                    seed: 31,
                    speech: Default::default(),
                    local: None,
                    cursor: install.cursor_palette.clone(),
                    palettes: None,
                    colour_blind: false,
                    xbrz_upscale: false,
                    watch: false,
                };
                let Done::Started(vfs, result, voices) = pollster::block_on(run_job(job)) else {
                    unreachable!()
                };
                let Ok(mut session) = *result else {
                    panic!("could not start {}", g.name)
                };
                assert!(session.play.watching());
                assert_eq!(session.map_id, expected);
                playable(&session, r, g.name);
                session.step();
                assert!(session.play.game.world.tick > 0);
                if players == 8 && theater == THEATERS[0] {
                    check_opening(&mut session, players, g.name);
                    if pack == Pack::Free && std::env::var_os("GLASNOST_SHOT_DIR").is_some() {
                        let mut watch = Client::new();
                        watch.resize((1100, 620));
                        watch.done(Done::Started(vfs, Box::new(Ok(session)), voices));
                        let s = watch.session.as_mut().unwrap();
                        s.set_centre(glasnost_render::projection::cell_top(size, size));
                        shot(
                            &mut watch,
                            pack,
                            &format!("watch-{}", g.name.replace(' ', "-")),
                        );
                    }
                }
                n += 1;
            }
        }
    }
    assert_eq!(n, 16);
}

/// Check the bots can convert their landing pads into actual bases.
fn check_opening(s: &mut Session, players: u8, name: &str) {
    use glasnost_sim::rules::Kind;
    for _ in 0..120 {
        s.step();
    }
    let w = &s.play.game.world;
    let yards: BTreeSet<_> = w
        .objects
        .values()
        .filter(|o| {
            o.on_map
                && o.kind == Kind::Building
                && w.rules().buildings[o.type_index as usize]
                    .raw
                    .construction_yard
                    == Some(true)
        })
        .filter_map(|o| o.owner)
        .collect();
    assert_eq!(yards.len(), usize::from(players), "{name} deployed bases");
}

#[test]
fn v2_generated_map_loads_through_layout_convert_and_sim() {
    use std::io::{Cursor, Write as _};
    use std::rc::Rc;
    use std::sync::Arc;

    use glasnost_app::game::mod_package::ModPackage;
    use glasnost_convert::game::{LoadOptions, load_with};
    use glasnost_fmt::image::IndexedImage;
    use glasnost_fmt::shp::{ShpWriter, WriteFrame};
    use glasnost_fmt::tmp::{TmpTile, TmpWriter, WriteTile};
    use glasnost_map::Theater;
    use glasnost_mapgen::{Palette, generate};
    use glasnost_rules::layers::Layers;
    use glasnost_sim::{
        econ::setup::{self, Player, Settings},
        load::new_game,
        rules::{Kind, SimRules},
    };
    use glasnost_vfs::{GameOptions, PickedFile, Vfs, source::MemSource};
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    let tmp_tile = |terrain_code: u8, slope: u8| -> Vec<u8> {
        TmpWriter {
            cells_x: 1,
            cells_y: 1,
            tile_width: 4,
            tile_height: 2,
            tiles: vec![Some(WriteTile {
                header: TmpTile {
                    offset: 0,
                    x: 0,
                    y: 0,
                    extra_offset: 0,
                    depth_offset: 0,
                    extra_depth_offset: 0,
                    extra_x: 0,
                    extra_y: 0,
                    extra_width: 0,
                    extra_height: 0,
                    flags: 0,
                    height: 0,
                    terrain_type: terrain_code,
                    ramp_type: slope,
                    radar_left: [0; 3],
                    radar_right: [0; 3],
                },
                diamond: vec![1; 4],
                depth: None,
                extra: None,
            })],
        }
        .write()
    };
    let shp_sprite = || -> Vec<u8> {
        ShpWriter {
            width: 8,
            height: 8,
            frames: vec![WriteFrame {
                x: 0,
                y: 0,
                image: IndexedImage::empty(),
                compression: 0,
            }],
        }
        .write()
    };

    let mut files = Vec::new();
    let mut put = |name: &str, bytes: Vec<u8>| {
        files.push(PickedFile {
            path: name.to_owned(),
            source: Rc::new(MemSource(bytes)),
        });
    };

    let theater_ini = "[General]\nClearTile=0\nWaterSet=1\nRampBase=2\nRampSmooth=3\n\
        [TileSet0000]\nFileName=clr\nTilesInSet=1\n\
        [TileSet0001]\nFileName=wat\nTilesInSet=1\n\
        [TileSet0002]\nFileName=rmp\nTilesInSet=20\n\
        [TileSet0003]\nFileName=rms\nTilesInSet=12\n";
    put("TEMPERATMD.INI", theater_ini.as_bytes().to_vec());
    put("clr01.TEM", tmp_tile(0, 0));
    put("wat01.TEM", tmp_tile(9, 0));
    for s in 1u8..=20 {
        put(&format!("rmp{s:02}.TEM"), tmp_tile(0, s));
    }
    for s in 1u8..=4 {
        for m in 0u8..3 {
            let idx = 3 * (s - 1) + m + 1;
            put(&format!("rms{idx:02}.TEM"), tmp_tile(0, s));
        }
    }

    let mut rules_ini = String::from(
        "\
[Countries]
0=Alpha
1=Beta
2=Neutral
[Sides]
SideA=Alpha,Beta
Civilian=Neutral
[Alpha]
Multiplay=yes
MultiplayPassive=no
Side=SideA
[Beta]
Multiplay=yes
MultiplayPassive=no
Side=SideA
[Neutral]
Multiplay=no
MultiplayPassive=yes
Side=Civilian
[BuildingTypes]
0=SYNOIL
1=SYNBUNK
[VehicleTypes]
0=SYNTANK
[InfantryTypes]
0=SYNINF
[Tiberiums]
0=ORE
1=GEMS
[OverlayTypes]
",
    );
    for i in 0..=110 {
        let name = match i {
            27 => "GEM01",
            102 => "ORE01",
            _ => "BLANK",
        };
        if name == "BLANK" {
            rules_ini.push_str(&format!("{i}=BLANK{i:03}\n"));
        } else {
            rules_ini.push_str(&format!("{i}={name}\n"));
        }
    }
    rules_ini.push_str(
        "\
[TerrainTypes]
0=SYNTREE
[General]
BaseUnit=SYNTANK
CliffBackImpassability=2
[Clear]
Buildable=yes
Foot=100%
Track=100%
Wheel=100%
[Tiberium]
Buildable=yes
Foot=100%
Track=100%
Wheel=100%
[Water]
Buildable=no
Foot=0%
Track=0%
Wheel=0%
[ORE]
Value=25
Image=1
[GEMS]
Value=50
Image=2
[ORE01]
Tiberium=yes
Land=Tiberium
[GEM01]
Tiberium=yes
Land=Tiberium
[SYNTREE]
Strength=200
Armor=wood
TemperateOccupationBits=7
SnowOccupationBits=7
[SYNOIL]
Strength=600
Armor=steel
Capturable=yes
NeedsEngineer=yes
ProduceCashStartup=500
ProduceCashAmount=25
ProduceCashDelay=100
[SYNBUNK]
Strength=500
Armor=concrete
CanBeOccupied=yes
CanOccupyFire=yes
MaxNumberOccupants=6
[SYNTANK]
Strength=400
Speed=6
Armor=heavy
Locomotor={4A582741-9839-11d1-B709-00A024DDAFD1}
SpeedType=Track
MovementZone=Normal
[SYNINF]
Strength=100
Speed=4
Armor=none
Locomotor={4A582744-9839-11d1-B709-00A024DDAFD1}
SpeedType=Foot
MovementZone=Infantry
",
    );
    let art_ini = "\
[ORE01]
Image=ORE01
[GEM01]
Image=GEM01
[SYNTREE]
Image=SYNTREE
Theater=yes
[SYNOIL]
Image=SYNOIL
Foundation=2x2
[SYNBUNK]
Image=SYNBUNK
Foundation=2x2
";
    put("RULESMD.INI", rules_ini.as_bytes().to_vec());
    put("ARTMD.INI", art_ini.as_bytes().to_vec());
    put("ORE01.SHP", shp_sprite());
    put("GEM01.SHP", shp_sprite());
    put("SYNTREE.TEM", shp_sprite());
    put("SYNOIL.SHP", shp_sprite());
    put("SYNBUNK.SHP", shp_sprite());

    let mut vfs = Vfs::default();
    pollster::block_on(vfs.mount_install(files));
    pollster::block_on(vfs.mount_startup(GameOptions {
        mod_layer: true,
        ..Default::default()
    }));

    let palette = pollster::block_on(Palette::load(&mut vfs.clone(), Theater::Temperate))
        .expect("synthetic palette should load");
    assert!(palette.has_ramps());
    assert_eq!(palette.trees(), &["SYNTREE"]);
    assert_eq!(palette.neutral_house(), Some("Neutral"));
    assert_eq!(palette.oil_derrick(), Some("SYNOIL"));
    assert_eq!(palette.structure_id("bunker"), Some("SYNBUNK"));

    let recipe = Recipe {
        pack: Pack::Free,
        seed: 1234,
        players: 2,
        size: 80,
        theater: Theater::Temperate,
    };
    let script = r#"
        map.require_version(2)
        map.elevate_rect(-18, -18, 18, 18, 1)
        map.start(-32, 0)
        map.start(0, 0)
        map.tree(-12, -12, 1)
        map.tree(12, 12, 1)
        map.structure(-24, -14, "oil")
        map.structure(24, 14, "bunker")
    "#;
    let map_bytes = generate(recipe, script, &palette).expect("v2 generate should succeed");

    // 1. Validate through mod_package::layout (packaging a mod ZIP with the generated map).
    let mut zw = ZipWriter::new(Cursor::new(Vec::new()));
    let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    let manifest = br#"{"schema":1,"name":"V2 Test","maps":[{"name":"Ridge","file":"ridge.map"}]}"#;
    zw.start_file("mod.json", opts).unwrap();
    zw.write_all(manifest).unwrap();
    zw.start_file("ridge.map", opts).unwrap();
    zw.write_all(&map_bytes).unwrap();
    let zip_bytes = zw.finish().unwrap().into_inner();
    let pkg =
        ModPackage::parse(&zip_bytes).expect("v2 generated map must pass mod layout validation");
    assert_eq!(pkg.name(), "V2 Test");

    // 2. Load through glasnost_convert + glasnost_sim and verify in-game world state.
    let loaded = pollster::block_on(load_with(
        &mut vfs.clone(),
        map_bytes,
        "v2-test.map".into(),
        Layers::PLAY_FIXES,
        LoadOptions {
            diagnostics: false,
            retain_tile_files: false,
        },
    ));
    let resolved = loaded.inputs.resolved.expect("rules resolve");
    let tiles = Arc::new(loaded.inputs.tiles.expect("tiles loaded"));
    let rules = Arc::new(SimRules::new(&resolved.ruleset, &resolved.sim_rules_hash));
    let game_setup = setup::skirmish(
        &rules,
        &[
            Player {
                name: "P1".into(),
                country: "Alpha".into(),
                start: Some(0),
                ai: false,
                values: Default::default(),
            },
            Player {
                name: "P2".into(),
                country: "Beta".into(),
                start: Some(1),
                ai: false,
                values: Default::default(),
            },
        ],
        Settings::default(),
        0,
        7,
    );
    let mut world = new_game(rules, &loaded.inputs.map, tiles, &game_setup)
        .expect("v2 generated map should start in glasnost_sim");

    // Verify placed terrain objects (2 trees) and neutral buildings (SYNOIL + SYNBUNK).
    let terrain_count = world
        .objects
        .values()
        .filter(|o| o.on_map && o.kind == Kind::Terrain)
        .count();
    assert_eq!(terrain_count, 2);

    let neutral_idx = world
        .houses
        .iter()
        .position(|h| h.name == "Neutral")
        .expect("Neutral house exists") as u8;
    let neutral_buildings: Vec<&str> = world
        .objects
        .values()
        .filter(|o| {
            o.on_map
                && o.kind == Kind::Building
                && o.owner == Some(glasnost_sim::world::HouseId(neutral_idx))
        })
        .map(|o| world.rules().buildings[o.type_index as usize].name.as_str())
        .collect();
    assert_eq!(neutral_buildings, vec!["SYNOIL", "SYNBUNK"]);

    // Verify elevated cells, ramp slope tile, and full MovementZone::Normal connectivity.
    let s0 = CellXY::new(80 - 32, 80);
    let s1 = CellXY::new(80, 80);
    let ramp = CellXY::new(80 - 19, 80);
    assert_eq!(world.cells.cell(s0).unwrap().level, 0);
    assert_eq!(world.cells.cell(s1).unwrap().level, 1);
    assert_eq!(world.cells.cell(ramp).unwrap().level, 0);
    assert_eq!(world.cells.cell(ramp).unwrap().slope, 1);
    assert_eq!(world.cells.cell(ramp).unwrap().land, land::CLEAR);
    assert!(regions::same_region_read(
        &world,
        MovementZone::Normal,
        s0,
        false,
        s1,
        false
    ));

    // Verify a tank can actually step from level-0 ramp onto level-1 plateau and tick cleanly.
    let tank = glasnost_sim::objects::create(
        &mut world,
        Kind::Vehicle,
        0,
        Some(glasnost_sim::world::HouseId(0)),
    );
    assert!(glasnost_sim::objects::place_in_play(
        &mut world, tank, ramp, 0
    ));
    let up =
        glasnost_sim::path::step_outcome(&world, tank, ramp, CellXY::new(ramp.x + 1, ramp.y), 0);
    assert_eq!(up, glasnost_sim::occupancy::Outcome::Clear);
    for _ in 0..5 {
        glasnost_sim::tick::step(&mut world);
    }
    assert_eq!(world.tick, 5);
}
