//! A synthetic release-build bench of the import (perf batch PC1, issues
//! #568 to #578). Ignored by default; run it with
//!
//! `cargo test --release -p glasnost-convert --test import_bench -- --ignored --nocapture`
//!
//! It builds an invented install in memory: rules with many types of every
//! main kind and long reference chains, an art database with a section per
//! type, sprites, models and motion files, a theater data file with its tile
//! files, and an invented map with packed terrain, overlay and preview. All
//! names and numbers are our own; nothing is game data.
//!
//! It times `import` without a theater, `import` with the temperate theater,
//! `game::load` of the map and `find_maps`, and prints a digest of each
//! result (the same before and after a change that must not change the
//! output). `GLASNOST_BENCH_TYPES` sets the types per kind (default 400),
//! `GLASNOST_BENCH_ROUNDS` the timed rounds (default 5; the median is shown).
//! Set `GLASNOST_BENCH_LARGE_MAP=1` for a 200 × 200 map with eight starts
//! and a terrain record for every legal cell (#570).

use std::fmt::Write as _;
use std::rc::Rc;
use std::time::Instant;

use glasnost_convert::map::synth::{MapText, Record, overlay_stream, record_bytes};
use glasnost_fmt::image::IndexedImage;
use glasnost_fmt::mix::{MixWriter, WriteLayout, id_hash};
use glasnost_fmt::shp::{ShpWriter, WriteFrame};
use glasnost_fmt::tmp::{TmpTile, TmpWriter, WriteTile};
use glasnost_fmt::vxl::{VxlWriter, synthetic_model};
use glasnost_rules::layers::Layers;
use glasnost_vfs::source::MemSource;
use glasnost_vfs::theater::Theater;
use glasnost_vfs::{GameOptions, PickedFile, Vfs};
use sha2::{Digest, Sha256};

fn short(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .take(8)
        .map(|b| format!("{b:02x}"))
        .collect()
}

fn shp(frames: u16, w: u16, h: u16) -> Vec<u8> {
    ShpWriter {
        width: w,
        height: h,
        frames: (0..frames)
            .map(|i| WriteFrame {
                x: 0,
                y: 0,
                image: IndexedImage::new(
                    u32::from(w),
                    u32::from(h),
                    vec![(i % 200) as u8 + 1; usize::from(w) * usize::from(h)],
                )
                .unwrap(),
                compression: 3,
            })
            .collect(),
    }
    .write()
}

fn tmp_tile() -> Vec<u8> {
    let header = TmpTile {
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
        terrain_type: 0,
        ramp_type: 0,
        radar_left: [0; 3],
        radar_right: [0; 3],
    };
    TmpWriter {
        cells_x: 2,
        cells_y: 2,
        tile_width: 60,
        tile_height: 30,
        tiles: (0..4)
            .map(|_| {
                Some(WriteTile {
                    header,
                    diamond: vec![3; 60 * 30 / 2],
                    depth: Some(vec![1; 60 * 30 / 2]),
                    extra: None,
                })
            })
            .collect(),
    }
    .write()
}

/// The invented rules, art, theater and map text, and the files they name.
struct Install {
    files: Vec<(String, Vec<u8>)>,
    map: Vec<u8>,
}

#[allow(clippy::too_many_lines)]
fn install(n: usize) -> Install {
    let mut rules = String::new();
    let mut art = String::new();
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    let list = |rules: &mut String, section: &str, prefix: &str| {
        let _ = writeln!(rules, "[{section}]");
        for i in 0..n {
            let _ = writeln!(rules, "{i}={prefix}{i}");
        }
    };
    rules.push_str("[General]\nAircraftCoefficientDefault=1.25\nInfantryCoefficientDefault=0.75\nVehicleCoefficientDefault=1.5\nBuildingCoefficientDefault=2.0\nOtherCoefficientDefault=0.5\n");
    rules.push_str("[Countries]\n0=LANDA\n1=LANDB\n[LANDA]\nSide=Left\nMultiplay=yes\n[LANDB]\nSide=Right\nMultiplay=yes\n");
    list(&mut rules, "InfantryTypes", "INF");
    list(&mut rules, "VehicleTypes", "VEH");
    list(&mut rules, "AircraftTypes", "AIR");
    list(&mut rules, "BuildingTypes", "BLD");
    list(&mut rules, "Animations", "ANM");
    list(&mut rules, "Warheads", "WHD");
    list(&mut rules, "ParticleSystems", "PSY");
    list(&mut rules, "Particles", "PRT");
    list(&mut rules, "VoxelAnims", "VXA");
    let shared_shp = shp(24, 40, 30);
    let model = VxlWriter {
        model: &synthetic_model(),
    }
    .write();
    let motion = glasnost_fmt::hva::synthetic_animation().write();
    for i in 0..n {
        let j = (i + 1) % n;
        let k = (i * 7 + 3) % n;
        // Weapons, projectiles and warheads by reference, with decimals.
        let _ = writeln!(
            rules,
            "[WPN{i}]\nDamage={}\nROF={}\nRange={}.{}\nProjectile=PRJ{}\nWarhead=WHD{k}\nAnim=ANM{i},ANM{j}\nSpeed=40\nReport=nothing\n\
             [PRJ{}]\nArcing=yes\nImage=ANM{j}\nTrailer=ANM{k}\n\
             [WHD{i}]\nVerses={}%,90%,80.5%,70%,60%,50%,40%,30%,20%,10%,5%\nAnimList=ANM{i},ANM{j},ANM{k}\nCellSpread=1.{}\nPercentAtMax=0.{}\nwall=yes\n",
            10 + i % 90,
            20 + i % 40,
            4 + i % 6,
            i % 10,
            i % (n / 2).max(1),
            i % (n / 2).max(1),
            100 - i % 50,
            i % 10,
            i % 9 + 1,
        );
        let _ = writeln!(
            rules,
            "[ANM{i}]\nNext=ANM{j}\nRate={}\nDamage=0.{}\nTrailer=ANM{k}\nExpireAnim=ANM{k}\nSpawns=PSY{i}\nTiberiumChainReaction=no\nrate=3\n",
            100 + i,
            i % 10
        );
        let _ = writeln!(
            rules,
            "[PSY{i}]\nHoldsWhat=PRT{i}\nBehavesLike={}\nLifetime={}\n\
             [PRT{i}]\nBehavesLike={}\nNextParticle=PRT{j}\nColorList=(255,0,0),(0,255,0),(0,0,255)\nDamage=0.{}\n\
             [VXA{i}]\nImage=VXA{i}\nDamage=5\nTrailer=ANM{i}\nMinAngularVelocity=1.{}\n",
            ["Smoke", "Spark", "Gas", "Fire"][i % 4],
            30 + i,
            ["Smoke", "Spark", "Gas", "Fire"][i % 4],
            i % 10,
            i % 10,
        );
        for (prefix, extra) in [
            ("INF", "Pip=green\nCrushable=yes\nFraidycat=no\n"),
            ("VEH", "Crusher=yes\nTurret=yes\nLocomotor=NotAClass\n"),
            ("AIR", "Landable=yes\nFlightLevel=500\nDock=BLD0\n"),
            (
                "BLD",
                "Foundation=2x2\nPower=-10\nFactory=UnitType\nSuperWeapon=NOPE\n",
            ),
        ] {
            let _ = writeln!(
                rules,
                "[{prefix}{i}]\nName={prefix} {i}\nPrimary=WPN{i}\nSecondary=WPN{j}\nElitePrimary=WPN{k}\n\
                 Prerequisite=BLD{k},BLD{j}\nStrength={}\nstrength=7\nArmor=light\nCost={}\nSpeed={}.{}\n\
                 Sight=5\nDamageParticleSystems=PSY{i},PSY{j},PSY{k}\nExplosion=ANM{i},ANM{j},MISSING{i}\n\
                 DeathWeapon=WPN{k}\nOccupyWeapon=WPN{j}\nOwner=LANDA,LANDB\nTechLevel=1\n\
                 AirstrikeTeamType=NOPE{i}\nImage={prefix}{i}\n{extra}",
                100 + i,
                200 + i * 3,
                4 + i % 7,
                i % 10,
            );
        }
        // Art: sections, chains, sequences and the files they name.
        let _ = writeln!(
            art,
            "[ANM{i}]\nImage=ANM{i}\nNext=ANM{j}\nRate=200\nTranslucent=yes\nShadow=yes\nStart=0\nEnd=20\n\
             [INF{i}]\nImage=INF{i}\nSequence=SEQ{}\nCameo=CAM{i}\n\
             [VEH{i}]\nVoxel=yes\nRemapable=yes\nCameo=CAM{i}\n\
             [AIR{i}]\nVoxel=yes\nCameo=CAM{i}\n\
             [BLD{i}]\nBuildup=BLD{i}MK\nFoundation=2x2\nNewTheater=yes\nActiveAnim=ANM{i}\nCameo=CAM{i}\nDockingOffset0=10,20,0\n\
             [VXA{i}]\nImage=VXA{i}\n",
            i % 8
        );
        for name in [
            format!("ANM{i}.SHP"),
            format!("INF{i}.SHP"),
            format!("BLD{i}.SHP"),
            format!("BLD{i}MK.SHP"),
            format!("CAM{i}.SHP"),
        ] {
            files.push((name, shared_shp.clone()));
        }
        for name in [format!("VEH{i}"), format!("AIR{i}"), format!("VXA{i}")] {
            files.push((format!("{name}.VXL"), model.clone()));
            files.push((format!("{name}.HVA"), motion.clone()));
        }
    }
    for s in 0..8 {
        let _ = writeln!(
            art,
            "[SEQ{s}]\nReady=0,1,1\nGuard=0,1,1\nWalk=8,6,6\nFire=164,6,6\nDie1=134,15,0\nIdle1=56,15,0\n"
        );
    }
    // The theater: 20 tilesets of 20 tiles each.
    let mut theater = String::from("[General]\nClearTile=0\n");
    let tile = tmp_tile();
    for s in 0..20 {
        let _ = writeln!(
            theater,
            "[TileSet{s:04}]\nSetName=Set {s}\nFileName=ts{s}\nTilesInSet=20\nAllowTiberium=yes\n"
        );
        for t in 1..=20 {
            files.push((format!("ts{s}{t:02}.tem"), tile.clone()));
        }
    }
    files.push(("rulesmd.ini".into(), rules.into_bytes()));
    files.push(("artmd.ini".into(), art.into_bytes()));
    files.push(("TEMPERATMD.INI".into(), theater.into_bytes()));
    for db in ["soundmd.ini", "evamd.ini", "thememd.ini"] {
        files.push((db.into(), b"[Section]\nKey=1\n".to_vec()));
    }
    let record = |x: u16, y: u16| Record {
        x,
        y,
        tile: i32::from((x + y) % 400),
        sub_tile: 0,
        level: (x / 10 % 3) as u8,
        ice: 0,
    };
    let mut records = Vec::new();
    let mut ini = if std::env::var("GLASNOST_BENCH_LARGE_MAP").as_deref() == Ok("1") {
        // spec: S-0009 claims 1, 3 and 7
        let area = glasnost_map::Footprint::new(200, 200, [2, 4, 196, 192]);
        for c in area.visiting_order(true) {
            records.push(record(c.x as u16, c.y as u16));
        }
        "[Basic]\nName=Large map\nNewINIFormat=4\n[Map]\nTheater=TEMPERATE\nSize=0,0,200,200\nLocalSize=2,4,196,192\n\
         [Waypoints]\n0=140140\n1=140200\n2=140260\n3=200260\n4=260260\n5=260200\n6=260140\n7=200140\n[Preview]\nSize=0,0,100,50\n".to_owned()
    } else {
        // Keep the original PC1 fixture and digest by default.
        let size = 100u16;
        for y in 0..size {
            for x in 0..size {
                records.push(record(x, y));
            }
        }
        format!(
            "[Basic]\nName=Bench map\nNewINIFormat=4\n[Map]\nTheater=TEMPERATE\nSize=0,0,{size},{size}\nLocalSize=2,4,96,92\n\
             [Waypoints]\n0=10010\n1=50050\n2=80080\n[Preview]\nSize=0,0,100,50\n"
        )
    };
    for i in (0..n).step_by(3) {
        let _ = writeln!(ini, "[VEH{i}]\nStrength={}\nSpeed=9.5\n", 300 + i);
    }
    let map = MapText {
        ini,
        terrain: Some(record_bytes(&records)),
        overlay: Some(overlay_stream(255, &[(5, 5, 1), (6, 5, 1)])),
        overlay_data: Some(overlay_stream(0, &[])),
        preview: Some(vec![7; 100 * 50 * 3]),
    }
    .text()
    .into_bytes();
    files.push(("bench.map".into(), map.clone()));
    Install { files, map }
}

fn mount(files: &[(String, Vec<u8>)]) -> Vfs {
    let mut entries: Vec<(u32, Vec<u8>)> =
        files.iter().map(|(n, b)| (id_hash(n), b.clone())).collect();
    entries.sort_by_key(|e| e.0);
    entries.dedup_by_key(|e| e.0);
    let mix = MixWriter {
        layout: WriteLayout::Plain,
        files: entries,
    }
    .write();
    let mut vfs = Vfs::default();
    pollster::block_on(vfs.mount_install(vec![PickedFile {
        path: "ra2md.mix".into(),
        source: Rc::new(MemSource(mix)),
    }]));
    pollster::block_on(vfs.mount_startup(GameOptions::default()));
    vfs
}

fn digest_import(i: &glasnost_convert::Import) -> String {
    short(&format!(
        "{}{:?}{:?}{:?}{:?}{:?}{:?}{:?}",
        glasnost_rules::jsonc::write(&i.tree),
        i.provenance,
        i.coverage,
        i.warnings,
        i.errors,
        i.arts,
        i.turret_tables,
        i.outcome
    ))
}

fn median(mut v: Vec<u128>) -> u128 {
    v.sort_unstable();
    v[v.len() / 2]
}

#[test]
#[ignore = "a bench: run in release with --ignored --nocapture"]
fn import_bench() {
    let n: usize = std::env::var("GLASNOST_BENCH_TYPES")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(400);
    let rounds: usize = std::env::var("GLASNOST_BENCH_ROUNDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(5);
    let inst = install(n);
    println!(
        "synthetic install: {n} types per kind, {} files, map {} bytes",
        inst.files.len(),
        inst.map.len()
    );
    let mut times: [Vec<u128>; 4] = Default::default();
    let mut digests = [String::new(), String::new(), String::new(), String::new()];
    for _ in 0..rounds {
        let mut vfs = mount(&inst.files);
        let t = Instant::now();
        let maps = pollster::block_on(glasnost_convert::find::find_maps(&vfs));
        times[0].push(t.elapsed().as_micros());
        digests[0] = short(&format!("{maps:?}"));

        let t = Instant::now();
        let i = pollster::block_on(glasnost_convert::import(
            &mut vfs,
            &glasnost_convert::ImportOptions::default(),
        ));
        times[1].push(t.elapsed().as_micros());
        digests[1] = digest_import(&i);

        let mut vfs = mount(&inst.files);
        let t = Instant::now();
        let i = pollster::block_on(glasnost_convert::import(
            &mut vfs,
            &glasnost_convert::ImportOptions {
                theater: Some(Theater::Temperate),
                ..Default::default()
            },
        ));
        times[2].push(t.elapsed().as_micros());
        digests[2] = digest_import(&i);

        let mut vfs = mount(&inst.files);
        let t = Instant::now();
        let g = pollster::block_on(glasnost_convert::game::load(
            &mut vfs,
            inst.map.clone(),
            "bench".into(),
            Layers::REFERENCE,
        ));
        times[3].push(t.elapsed().as_micros());
        digests[3] = short(&format!(
            "{}{:?}{:?}{:?}{:?}{:?}{:?}",
            digest_import(&g.import),
            g.resolved.as_ref().map(|r| r.sim_rules_hash.clone()),
            g.map,
            g.map_warnings,
            g.catalogue,
            g.tiles,
            g.problems
        ));
        println!(
            "  round: warnings {}, map warnings {}, problems {}",
            g.import.warnings.len(),
            g.map_warnings.len(),
            g.problems.len()
        );
    }
    for (k, label) in [
        "find_maps",
        "import (no theater)",
        "import (temperate)",
        "game::load (map)",
    ]
    .iter()
    .enumerate()
    {
        println!(
            "{label}: median {} us over {rounds} rounds; digest {}",
            median(times[k].clone()),
            digests[k]
        );
    }
}
