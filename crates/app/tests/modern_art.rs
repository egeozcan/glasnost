//! Optional end-to-end check on our generated free pack and the same
//! folder plus the modern_art example. See docs/art-packs.md.

#![cfg(not(target_arch = "wasm32"))]

use glasnost_ai::game::Game;
use glasnost_app::game::bench::{BenchOptions, start_headless};
use glasnost_app::game::session::Session;
use glasnost_net::start::StartInfo;
use glasnost_render::projection::project_lifted;
use glasnost_sim::save::Replay;
use glasnost_ui::geom::Scale;

fn start(var: &str) -> (Session, StartInfo) {
    let path = std::env::var(var).expect("set the two generated pack paths");
    let opts = BenchOptions::parse("map=0,seed=4242,players=2").unwrap();
    let (client, hash) = start_headless(opts, &path).expect("free pack");
    let mut session = client.session.unwrap();
    assert!(
        !session
            .loaded
            .map_warnings
            .iter()
            .any(|w| w.contains("glasnost-art"))
    );
    let game = &session.play.game;
    let start = StartInfo::new(
        "test",
        &game.world.rules().hash,
        &hash,
        &game.replay().setup,
        Default::default(),
    );
    let size = (1024, 640);
    session.resize(size, Scale::one(size));
    (session, start)
}

#[test]
#[ignore = "uses the generated free pack and the documented example"]
fn optional_art_changes_pixels_but_not_saves_replays_or_multiplayer_state() {
    // Same headroom as the native loader for debug import/map building.
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(compare)
        .unwrap()
        .join()
        .unwrap();
}

fn compare() {
    let (mut original, a) = start("GLASNOST_FREE_PACK");
    let (mut custom, b) = start("GLASNOST_MODERN_PACK");
    assert_eq!(a.mismatch(&b), None);
    for s in [&mut original, &mut custom] {
        let w = s.play.world();
        let car = w
            .objects
            .values()
            .find(|o| {
                o.on_map
                    && w.rules()
                        .unit(o.kind, o.type_index)
                        .is_some_and(|ty| ty.name == "VCBEETLE")
            })
            .unwrap();
        s.set_centre(project_lifted(car.pos.x, car.pos.y, car.pos.z));
    }
    for i in 1..=90 {
        original.step();
        custom.step();
        if i % 30 == 0 {
            assert_eq!(
                original.play.game.state_hash(),
                custom.play.game.state_hash()
            );
        }
    }
    let count = |s: &Session| {
        s.scene()
            .items
            .iter()
            .filter(|i| s.scene().is_rgba(i.image))
            .count()
    };
    assert_eq!(count(&original), 0);
    assert!(count(&custom) >= 3);
    assert!(original.map_rgba() != custom.map_rgba());
    let game = &original.play.game;
    let other = &custom.play.game;
    assert!(game.save() == other.save());
    assert!(game.replay().to_bytes() == other.replay().to_bytes());
    for (from, to) in [(&original, &custom), (&custom, &original)] {
        let world = to.play.world();
        let rules = world.rules.clone().unwrap();
        let catalogue = world.catalogue.clone().unwrap();
        let restored =
            Game::load(&from.play.game.save(), rules.clone(), catalogue.clone()).unwrap();
        let replay = Replay::from_bytes(&from.play.game.replay().to_bytes()).unwrap();
        let played = Game::run_replay(&replay, rules, &to.loaded.map, catalogue, |_| {}).unwrap();
        assert_eq!(restored.state_hash(), to.play.game.state_hash());
        assert_eq!(played.state_hash(), to.play.game.state_hash());
    }
}

#[test]
fn legacy_and_hd_art_mods_share_deterministic_state_saves_and_replays() {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(compare_synthetic_legacy_and_hd)
        .unwrap()
        .join()
        .unwrap();
}

fn make_png(w: u32, h: u32, rgba: [u8; 4]) -> Vec<u8> {
    let img = image::RgbaImage::from_pixel(w, h, image::Rgba(rgba));
    let mut buf = std::io::Cursor::new(Vec::new());
    img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
    buf.into_inner()
}

fn make_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    use std::io::Write as _;
    use zip::{CompressionMethod, ZipWriter, write::SimpleFileOptions};

    let mut zip = ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for &(name, data) in files {
        let options = SimpleFileOptions::default().compression_method(if data.len() < 1024 {
            CompressionMethod::Stored
        } else {
            CompressionMethod::Deflated
        });
        zip.start_file(name, options).unwrap();
        zip.write_all(data).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

fn synthetic_install() -> Vec<glasnost_vfs::PickedFile> {
    use std::fmt::Write as _;
    use std::rc::Rc;

    use glasnost_convert::map::synth::{MapText, Record, record_bytes};
    use glasnost_fmt::{
        csf::{Csf, CsfLabel, CsfString},
        image::IndexedImage,
        mix::{MixWriter, WriteLayout, id_hash},
        shp::{ShpWriter, WriteFrame},
        tmp::{TmpTile, TmpWriter, WriteTile},
    };
    use glasnost_vfs::{MemSource, PickedFile};

    fn tile(terrain_type: u8) -> Vec<u8> {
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
                    terrain_type,
                    ramp_type: 0,
                    radar_left: [0; 3],
                    radar_right: [0; 3],
                },
                diamond: vec![1; 4],
                depth: None,
                extra: None,
            })],
        }
        .write()
    }

    let mut rules = String::from(
        "[General]\nBaseUnit=SCOUT\n\
         [Countries]\n0=East\n1=West\n[East]\nMultiplay=yes\n[West]\nMultiplay=yes\n\
         [Clear]\nBuildable=yes\nFoot=1\nTrack=1\nWheel=1\n[Tiberium]\nFoot=1\nTrack=1\nWheel=1\n[Water]\nFoot=0\nTrack=0\nWheel=0\n\
         [Tiberiums]\n0=Copper\n1=Ruby\n[Copper]\nValue=5\nImage=1\n[Ruby]\nValue=7\nImage=2\n\
         [Animations]\n0=Flicker\n\
         [VehicleTypes]\n0=SCOUT\n\
         [SCOUT]\nImage=SCOUT\nStrength=100\nOwner=East,West\nCost=100\nSpeed=6\nPoints=10\nSight=4\nSpeedType=Track\n\
         [OverlayTypes]\n",
    );
    for i in 0..=102 {
        writeln!(rules, "{i}=Patch{i}").unwrap();
    }
    for i in [27, 102] {
        writeln!(rules, "[Patch{i}]\nTiberium=yes\nCellAnim=Flicker").unwrap();
    }
    let map = MapText {
        ini: "[Basic]\nName=North\nNewINIFormat=4\n[Map]\nTheater=TEMPERATE\n\
              Size=0,0,40,40\nLocalSize=2,4,36,32\n[Waypoints]\n0=10010\n1=20020\n"
            .into(),
        terrain: Some(record_bytes(&[Record {
            x: 10,
            y: 10,
            tile: 0,
            sub_tile: 0,
            level: 0,
            ice: 0,
        }])),
        ..Default::default()
    };
    let scout_shp = ShpWriter {
        width: 4,
        height: 4,
        frames: vec![WriteFrame {
            x: 0,
            y: 0,
            image: IndexedImage::new(4, 4, vec![1; 16]).unwrap(),
            compression: 1,
        }],
    }
    .write();

    let mut entries = vec![
        (id_hash("rulesmd.ini"), rules.into_bytes()),
        (id_hash("north.map"), map.text().into_bytes()),
        (id_hash("scout.shp"), scout_shp),
    ];
    for (name, ext) in [("temperatmd.ini", "tem"), ("snowmd.ini", "sno")] {
        entries.push((
            id_hash(name),
            b"[General]\nClearTile=0\nWaterSet=1\n\
              [TileSet0000]\nFileName=soil\nTilesInSet=1\nAllowTiberium=yes\n\
              [TileSet0001]\nFileName=pool\nTilesInSet=1\n"
                .to_vec(),
        ));
        entries.push((id_hash(&format!("soil01.{ext}")), tile(0)));
        entries.push((id_hash(&format!("pool01.{ext}")), tile(9)));
    }
    entries.sort_by_key(|e| e.0);
    let mix = MixWriter {
        layout: WriteLayout::Plain,
        files: entries,
    }
    .write();
    let table = Csf {
        version: 3,
        language: 0,
        unused: 0,
        labels: vec![CsfLabel {
            name: b"North".to_vec(),
            strings: vec![CsfString {
                units: "North".encode_utf16().collect(),
                extra: None,
            }],
        }],
    }
    .write();
    let lang = MixWriter {
        layout: WriteLayout::Plain,
        files: vec![(id_hash("ra2md.csf"), table)],
    }
    .write();
    vec![
        PickedFile {
            path: "langmd.mix".into(),
            source: Rc::new(MemSource(lang)),
        },
        PickedFile {
            path: "ra2md.mix".into(),
            source: Rc::new(MemSource(mix)),
        },
    ]
}

fn start_synthetic_with_mod(zip_bytes: &[u8]) -> (Session, StartInfo) {
    use std::sync::Arc;

    use glasnost_app::game::client::{Client, ModChoice, run_job};
    use glasnost_app::game::mod_package::ModPackage;
    use glasnost_app::game::play::Button;
    use glasnost_sim::targeting::Modifiers;
    use glasnost_ui::geom::Point;
    use glasnost_ui::menu::MenuHit;
    use glasnost_ui::setup::SetupHit;
    use glasnost_ui::shell::Screen;

    let run_jobs = |c: &mut Client| {
        while let Some(job) = c.job.take() {
            c.done(pollster::block_on(Box::pin(run_job(job))));
        }
    };
    let click = |c: &mut Client, r: glasnost_ui::geom::Rect| {
        let p = Point::new(r.x + r.w / 2, r.y + r.h / 2);
        c.pointer_moved(p);
        c.pointer_down(Button::Left, p);
        c.pointer_up(Button::Left, p, Modifiers::default());
    };

    let pkg = Arc::new(ModPackage::parse(zip_bytes).expect("mod ZIP parses"));
    let mut client = Client::new();
    client.resize((960, 720));
    client.mount(synthetic_install());
    run_jobs(&mut client);
    assert!(
        client.install.is_some(),
        "synthetic install failed: {}",
        client.status
    );

    client.select_mod(ModChoice::Loaded(pkg));
    run_jobs(&mut client);
    assert!(
        client.active_mod().is_some(),
        "mod failed to activate: {}",
        client.status
    );

    let _ = client.frame();
    let skirmish = client.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(&mut client, skirmish);
    client.update(0);
    assert_eq!(client.shell.screen, Screen::Setup, "{}", client.status);

    let _ = client.frame();
    client.next_seed = 4242;
    let start_btn = client.setup_targets.rect_of(&SetupHit::Start_).unwrap();
    click(&mut client, start_btn);
    run_jobs(&mut client);
    assert_eq!(client.shell.screen, Screen::Game, "{}", client.status);

    let session = client.session.take().expect("active session");
    assert!(
        !session
            .loaded
            .map_warnings
            .iter()
            .any(|w| w.contains("glasnost-art")),
        "unexpected art warnings: {:?}",
        session.loaded.map_warnings
    );
    let game = &session.play.game;
    let start = StartInfo::new(
        "test",
        &game.world.rules().hash,
        &session.map_id,
        &game.replay().setup,
        Default::default(),
    );
    (session, start)
}

fn compare_synthetic_legacy_and_hd() {
    use glasnost_app::game::mod_package::ModPackage;
    use sha2::{Digest as _, Sha256};

    let legacy_manifest = br#"{
        "schema": 1,
        "name": "LegacyArt",
        "art": "glasnost-art/pack.json",
        "vehicle_destroyed": { "file": "fx.png", "columns": 2, "rows": 1 }
    }"#;
    let legacy_pack = br#"{
        "version": 1,
        "entries": [
            { "sprite": "SCOUT.SHP", "file": "sprite.png", "columns": 1, "rows": 1 },
            { "icon": "SCOUT", "file": "icon.png" }
        ]
    }"#;
    let legacy_zip = make_zip(&[
        ("mod.json", legacy_manifest),
        ("fx.png", &make_png(8, 4, [255, 80, 20, 255])),
        ("glasnost-art/pack.json", legacy_pack),
        (
            "glasnost-art/sprite.png",
            &make_png(4, 4, [40, 200, 80, 255]),
        ),
        (
            "glasnost-art/icon.png",
            &make_png(4, 4, [20, 120, 240, 255]),
        ),
    ]);

    let hd_manifest = br#"{
        "schema": 1,
        "name": "HdArt",
        "art": "glasnost-art/pack.json",
        "vehicle_destroyed": { "file": "fx.png", "columns": 2, "rows": 1, "scale": 2 }
    }"#;
    let hd_pack = br#"{
        "version": 2,
        "entries": [
            { "sprite": "SCOUT.SHP", "file": "sprite.png", "columns": 1, "rows": 1, "scale": 2 },
            { "icon": "SCOUT", "file": "icon.png", "scale": 2 }
        ]
    }"#;
    let hd_zip = make_zip(&[
        ("mod.json", hd_manifest),
        ("fx.png", &make_png(16, 8, [255, 120, 40, 255])),
        ("glasnost-art/pack.json", hd_pack),
        (
            "glasnost-art/sprite.png",
            &make_png(8, 8, [80, 240, 120, 255]),
        ),
        (
            "glasnost-art/icon.png",
            &make_png(8, 8, [60, 160, 255, 255]),
        ),
    ]);

    // Sanity-check both archives parse and are genuinely distinct inputs.
    // Direct assertions on `pub(super)` `package.archive` / `package.info().zip`
    // live in `crates/app/src/game/mod_package/tests.rs`.
    let legacy_pkg = ModPackage::parse(&legacy_zip).expect("legacy v1 mod ZIP");
    let hd_pkg = ModPackage::parse(&hd_zip).expect("HD v2 mod ZIP");
    assert_eq!(legacy_pkg.name(), "LegacyArt");
    assert_eq!(hd_pkg.name(), "HdArt");
    assert_ne!(legacy_zip, hd_zip);
    assert_ne!(Sha256::digest(&legacy_zip), Sha256::digest(&hd_zip));

    let (mut legacy, a) = start_synthetic_with_mod(&legacy_zip);
    let (mut hd, b) = start_synthetic_with_mod(&hd_zip);
    assert_eq!(a.mismatch(&b), None);

    for s in [&mut legacy, &mut hd] {
        let w = s.play.world();
        let scout = w
            .objects
            .values()
            .find(|o| {
                o.on_map
                    && w.rules()
                        .unit(o.kind, o.type_index)
                        .is_some_and(|ty| ty.name == "SCOUT")
            })
            .unwrap();
        s.set_centre(project_lifted(scout.pos.x, scout.pos.y, scout.pos.z));
    }

    for i in 1..=90 {
        legacy.step();
        hd.step();
        if i % 30 == 0 {
            assert_eq!(legacy.play.game.state_hash(), hd.play.game.state_hash());
        }
    }

    assert!(!legacy.scene().has_scaled_images());
    assert!(hd.scene().has_scaled_images());

    let legacy_save = legacy.play.game.save();
    let hd_save = hd.play.game.save();
    assert_eq!(legacy_save, hd_save);

    let legacy_replay = legacy.play.game.replay().to_bytes();
    let hd_replay = hd.play.game.replay().to_bytes();
    assert_eq!(legacy_replay, hd_replay);

    for (from, to) in [(&legacy, &hd), (&hd, &legacy)] {
        let world = to.play.world();
        let rules = world.rules.clone().unwrap();
        let catalogue = world.catalogue.clone().unwrap();
        let restored =
            Game::load(&from.play.game.save(), rules.clone(), catalogue.clone()).unwrap();
        let replay = Replay::from_bytes(&from.play.game.replay().to_bytes()).unwrap();
        let played = Game::run_replay(&replay, rules, &to.loaded.map, catalogue, |_| {}).unwrap();
        assert_eq!(restored.state_hash(), to.play.game.state_hash());
        assert_eq!(played.state_hash(), to.play.game.state_hash());
    }
}
