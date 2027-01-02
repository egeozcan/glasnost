//! Tests for scripted campaign packaging, strict manifest/locale/scenario/media
//! validation, checked budgets, deterministic `pack`/`pack_split`, script
//! isolation (`LaunchPrograms`), action-listener detection, and `#636` module
//! linking inside campaign mission controllers (`#631`).

use std::collections::BTreeSet;
use std::fs;
use std::path::Path;

use glasnost_audio::CueBus;
use glasnost_fmt::pcm::Pcm;
use glasnost_sim::mission::{MissionKey, MissionRuntimeMeta};
use serde_json::{Value, json};

use super::*;
use crate::game::mod_package::campaign::{
    MAX_CAMPAIGN_ART_PIXELS, MAX_CAMPAIGN_TEXT_BYTES, MAX_LOCALE_BYTES,
};

fn tiny_3_starts() -> String {
    let cells = Footprint::new(12, 12, [0, 0, 12, 12]).visiting_order(false);
    let records = cells
        .iter()
        .map(|p| Record {
            x: p.x as u16,
            y: p.y as u16,
            tile: 0,
            sub_tile: 0,
            level: 0,
            ice: 0,
        })
        .collect::<Vec<_>>();
    MapText {
        ini: "[Basic]\nNewINIFormat=4\n[Map]\nSize=0,0,12,12\nLocalSize=0,0,12,12\nTheater=TEMPERATE\n\
            [Waypoints]\n0=9010\n1=12012\n2=14015\n\
            [Header]\nNumberStartingPoints=3\nStartX=0\nStartY=0\nWidth=24\nHeight=24\n\
            Waypoint1=13,7\nWaypoint2=13,12\nWaypoint3=13,17\n\
            [Preview]\nSize=0,0,2,2\n"
            .into(),
        terrain: Some(record_bytes(&records)),
        preview: Some(vec![111; 12]),
        ..Default::default()
    }
    .text()
}

fn synthetic_wav(sample_rate: u32, frames: usize) -> Vec<u8> {
    Pcm {
        sample_rate,
        channels: 1,
        samples: vec![1200i16; frames],
    }
    .to_wav()
}

fn solo_scenario_json() -> String {
    json!({
        "houses": [
            {"id": "crew", "role": "human", "country": "Americans", "team": 1, "start": 0, "credits": 500},
            {"id": "guard", "role": "ai", "country": "Russians", "team": 2, "start": 1, "credits": 300}
        ],
        "forces": [
            {"kind": "unit", "type": "MTNK", "owner": "crew", "x": 10, "y": 9, "facing": 64},
            {"kind": "building", "type": "GAREFN", "owner": "guard", "x": 15, "y": 14},
            {"kind": "building", "type": "CAPOWR", "owner": "neutral", "x": 12, "y": 12}
        ],
        "waypoints": [
            {"id": "rally", "x": 11, "y": 10}
        ],
        "zones": [
            {"id": "dock", "x1": 10, "y1": 10, "x2": 12, "y2": 12}
        ]
    })
    .to_string()
}

fn coop_scenario_json() -> String {
    json!({
        "houses": [
            {"id": "alpha", "role": "human", "country": "Americans", "team": 1, "start": 0, "credits": 750},
            {"id": "bravo", "role": "human", "country": "British", "team": 1, "start": 1, "credits": 750},
            {"id": "fort", "role": "ai", "country": "Russians", "team": 2, "start": 2, "credits": 1000}
        ],
        "forces": [
            {"kind": "unit", "type": "MTNK", "owner": "alpha", "x": 10, "y": 9},
            {"kind": "unit", "type": "MTNK", "owner": "bravo", "x": 12, "y": 12, "facing": 128},
            {"kind": "building", "type": "NACNST", "owner": "fort", "x": 15, "y": 14}
        ],
        "waypoints": [
            {"id": "drop", "x": 11, "y": 11}
        ],
        "zones": [
            {"id": "gate", "x1": 10, "y1": 10, "x2": 11, "y2": 11}
        ]
    })
    .to_string()
}

fn base_locale_en() -> Value {
    json!({
        "story": "Northern Front",
        "m1_title": "Harbor Dawn",
        "m1_intel": "Secure the harbor pier before enemy armor arrives.",
        "m1_win": "Harbor secured.",
        "m1_loss": "The landing party was lost.",
        "obj_hold": "Hold the pier",
        "tx_found": "Contact spotted near the eastern pier.",
        "m2_title": "Twin Bridges",
        "m2_intel": "Coordinate both strike teams to clear the crossings.",
        "obj_clear": "Clear both bridges"
    })
}

fn minimal_manifest(id: &str, name: &str, campaign: Value, extra_scripts: Vec<Value>) -> Value {
    let mut scripts = extra_scripts;
    scripts.push(json!({
        "file": "mission.lua",
        "api_version": 2,
        "hud": true,
        "events": ["start"],
        "mission": true
    }));
    json!({
        "schema": 1,
        "id": id,
        "version": "1.0",
        "name": name,
        "maps": [{"name": "Harbor", "file": "harbor.map"}],
        "scripts": scripts,
        "campaign": campaign
    })
}

fn minimal_one_mission_campaign() -> Value {
    json!({
        "title": "story",
        "default_locale": "en",
        "locales": [{"id": "en", "file": "en.json"}],
        "missions": [{
            "id": "bay",
            "mode": "solo",
            "map": "Harbor",
            "scenario": "bay.json",
            "title": "m1_title",
            "intel": "m1_intel",
            "objectives": [{"id": "hold", "text": "obj_hold"}]
        }]
    })
}

fn write_rel(root: &Path, rel: &str, data: impl AsRef<[u8]>) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, data).unwrap();
}

#[test]
fn deterministic_pack_two_mission_solo_coop_and_standalone() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("camp_src");
    let manifest = json!({
        "schema": 1,
        "id": "north-front",
        "version": "1.2.0",
        "name": "Northern Front",
        "maps": [
            {"name": "Harbor", "file": "maps/harbor.map"},
            {"name": "Bridges", "file": "maps/bridges.map"}
        ],
        "scripts": [{
            "file": "scripts/ctrl.lua",
            "api_version": 2,
            "hud": true,
            "events": ["start"],
            "every": 15,
            "mission": true
        }],
        "campaign": {
            "title": "story",
            "default_locale": "en",
            "locales": [
                {"id": "en", "file": "loc/en.json"},
                {"id": "es", "file": "loc/es.json"}
            ],
            "art": [
                {"id": "landing", "file": "art/landing.png"}
            ],
            "cues": [
                {"id": "radio", "file": "audio/radio.wav", "bus": "voice"},
                {"id": "theme", "file": "audio/theme.wav", "bus": "music"}
            ],
            "missions": [
                {
                    "id": "bay",
                    "mode": "solo",
                    "map": "Harbor",
                    "scenario": "scenarios/bay.json",
                    "title": "m1_title",
                    "intel": "m1_intel",
                    "art": "landing",
                    "cue": "radio",
                    "objectives": [{"id": "rescue", "text": "obj_hold"}],
                    "transmissions": [{"id": "rescue", "text": "tx_found", "cue": "radio"}],
                    "win_text": "m1_win",
                    "loss_text": "m1_loss",
                    "win_cue": "theme",
                    "loss_cue": "radio"
                },
                {
                    "id": "bridges",
                    "mode": "coop",
                    "map": "Bridges",
                    "scenario": "scenarios/bridges.json",
                    "title": "m2_title",
                    "intel": "m2_intel",
                    "art": "landing",
                    "objectives": [{"id": "clear", "text": "obj_clear"}]
                }
            ]
        }
    });
    let es = json!({
        "story": "Frente Norte",
        "m1_title": "Alba del Puerto"
    });
    write_rel(&src, "mod.json", manifest.to_string());
    write_rel(&src, "maps/harbor.map", tiny().text());
    write_rel(&src, "maps/bridges.map", tiny_3_starts());
    write_rel(&src, "scripts/ctrl.lua", "memory.init = true");
    write_rel(&src, "loc/en.json", base_locale_en().to_string());
    write_rel(&src, "loc/es.json", es.to_string());
    write_rel(
        &src,
        "art/landing.png",
        art::tests::png(16, 12, [40, 80, 120, 255]),
    );
    write_rel(&src, "audio/radio.wav", synthetic_wav(8000, 400));
    write_rel(&src, "audio/theme.wav", synthetic_wav(8000, 600));
    write_rel(&src, "scenarios/bay.json", solo_scenario_json());
    write_rel(&src, "scenarios/bridges.json", coop_scenario_json());

    let out1 = tmp.path().join("camp1.zip");
    let out2 = tmp.path().join("camp2.zip");
    let rep1 = pack::pack(&src, &out1).unwrap();
    let rep2 = pack::pack(&src, &out2).unwrap();
    assert_eq!(rep1["files"], rep2["files"]);
    assert_eq!(fs::read(&out1).unwrap(), fs::read(&out2).unwrap());

    let pkg = ModPackage::read(&out1).unwrap();
    assert!(pkg.is_shared_eligible());
    assert_eq!(pkg.info().scripts.gameplay, 1);
    assert_eq!(pkg.mission_script_index(), Some(0));
    assert_eq!(pkg.map_raw_names(), &["Harbor", "Bridges"]);
    let camp = pkg.campaign().unwrap();
    assert_eq!(camp.missions.len(), 2);
    assert_eq!(camp.missions[0].mode, campaign::CampaignMode::Solo);
    assert!(camp.missions[0].requires.is_empty());
    assert_eq!(camp.missions[1].mode, campaign::CampaignMode::Coop);
    assert_eq!(camp.missions[1].requires, vec!["bay"]);
    // Transmission ID equals objective ID ("rescue") and is accepted.
    assert_eq!(camp.missions[0].transmissions[0].id, "rescue");
    assert_eq!(camp.cues[0].bus, CueBus::Voice);
    assert_eq!(camp.cues[1].bus, CueBus::Music);
    assert_eq!(camp.art[0].image.width, 16);
    assert_eq!(camp.art[0].image.height, 12);
    assert_eq!(camp.art_pixels(), 192);
    assert!(pkg.unique_audio_bytes() > 0);
    assert!(camp.text_bytes() > 0);

    // 1-mission standalone campaign packs cleanly too.
    let solo_src = tmp.path().join("standalone");
    write_rel(
        &solo_src,
        "mod.json",
        minimal_manifest("solo-op", "Solo Op", minimal_one_mission_campaign(), vec![]).to_string(),
    );
    write_rel(&solo_src, "harbor.map", tiny().text());
    write_rel(&solo_src, "mission.lua", "memory.ok = true");
    write_rel(&solo_src, "en.json", base_locale_en().to_string());
    write_rel(&solo_src, "bay.json", solo_scenario_json());
    let solo_out = tmp.path().join("solo.zip");
    pack::pack(&solo_src, &solo_out).unwrap();
    let solo_pkg = ModPackage::read(&solo_out).unwrap();
    assert_eq!(solo_pkg.campaign().unwrap().missions.len(), 1);
}

#[test]
fn split_pack_keeps_campaign_in_base_and_rejects_visuals_or_client_only() {
    let tmp = tempfile::tempdir().unwrap();
    let src = tmp.path().join("camp_split");
    let mut camp = minimal_one_mission_campaign();
    camp["art"] = json!([{"id": "banner", "file": "art/banner.png"}]);
    camp["missions"][0]["art"] = json!("banner");
    write_rel(
        &src,
        "mod.json",
        minimal_manifest("split-camp", "Split Camp", camp, vec![]).to_string(),
    );
    write_rel(&src, "harbor.map", tiny().text());
    write_rel(&src, "mission.lua", "memory.ok = true");
    write_rel(&src, "en.json", base_locale_en().to_string());
    write_rel(&src, "bay.json", solo_scenario_json());
    write_rel(
        &src,
        "art/banner.png",
        art::tests::png(8, 8, [10, 20, 30, 255]),
    );

    let base1 = tmp.path().join("base1.zip");
    let rep1 = pack_split::pack_split_cosmetics(&src, &base1).unwrap();
    assert!(rep1.get("visuals").is_none());

    // Adding visuals/ produces bit-identical base ZIP plus client-only sidecar.
    write_rel(
        &src,
        "visuals/vfx.json",
        json!({"schema": 1, "beams": {"ray": {"duration_ms": 120, "color": [255, 255, 0, 255]}}})
            .to_string(),
    );
    let base2 = tmp.path().join("base2.zip");
    let rep2 = pack_split::pack_split_cosmetics(&src, &base2).unwrap();
    assert_eq!(fs::read(&base1).unwrap(), fs::read(&base2).unwrap());
    assert_eq!(rep2["visuals"]["id"], json!("split-camp-visuals"));

    // Referencing Visuals/ from campaign art is rejected before writing outputs.
    let mut bad_camp = minimal_one_mission_campaign();
    bad_camp["art"] = json!([{"id": "banner", "file": "Visuals/banner.png"}]);
    write_rel(
        &src,
        "mod.json",
        minimal_manifest("split-camp", "Split Camp", bad_camp, vec![]).to_string(),
    );
    write_rel(&src, "visuals/banner.png", art::tests::png(8, 8, [255; 4]));
    let base3 = tmp.path().join("base3.zip");
    let err = pack_split::pack_split_cosmetics(&src, &base3).unwrap_err();
    assert!(err.contains("visuals/"), "{err}");
    assert!(!base3.exists());
    assert!(!tmp.path().join("base3-visuals.zip").exists());

    // Campaign cannot combine with client_only: true.
    let mut mixed = minimal_manifest(
        "bad-local",
        "Bad Local",
        minimal_one_mission_campaign(),
        vec![],
    );
    mixed["client_only"] = json!(true);
    let why = error(&[
        ("mod.json", mixed.to_string().as_bytes()),
        ("harbor.map", tiny().text().as_bytes()),
        ("mission.lua", b"memory.ok = true"),
        ("en.json", base_locale_en().to_string().as_bytes()),
        ("bay.json", solo_scenario_json().as_bytes()),
    ]);
    assert!(why.contains("cannot be combined with gameplay"), "{why}");
}

#[test]
fn locale_fallback_shortest_cap_and_extra_key_rejection() {
    let make = |en: &str, es: &str, camp: Value| {
        let m = minimal_manifest("loc-test", "Loc Test", camp, vec![]);
        ModPackage::parse(&zip(&[
            ("mod.json", m.to_string().as_bytes()),
            ("harbor.map", tiny().text().as_bytes()),
            ("mission.lua", b"memory.ok = true"),
            ("en.json", en.as_bytes()),
            ("es.json", es.as_bytes()),
            ("bay.json", solo_scenario_json().as_bytes()),
        ]))
    };

    let mut camp = minimal_one_mission_campaign();
    camp["locales"] = json!([
        {"id": "en", "file": "en.json"},
        {"id": "es", "file": "es.json"}
    ]);
    // Key `shared_k` used as BOTH mission title (64) and objective text (48) -> cap 48!
    camp["missions"][0]["title"] = json!("shared_k");
    camp["missions"][0]["objectives"][0]["text"] = json!("shared_k");

    let en_exact = json!({
        "story": "X".repeat(64),
        "shared_k": "A".repeat(48),
        "m1_intel": "I".repeat(1024)
    });
    let es_exact = json!({
        "shared_k": "B".repeat(48)
    });
    let pkg = make(&en_exact.to_string(), &es_exact.to_string(), camp.clone()).unwrap();
    let c = pkg.campaign().unwrap();
    assert_eq!(
        c.localize(Some("es"), "shared_k"),
        Some("B".repeat(48).as_str())
    );
    // Missing key in es falls back to default locale en.
    assert_eq!(
        c.localize(Some("es"), "story"),
        Some("X".repeat(64).as_str())
    );
    // Unknown locale tag falls back to default locale en.
    assert_eq!(c.resolve_locale(Some("fr")), "en");
    assert_eq!(
        c.localize(Some("fr"), "shared_k"),
        Some("A".repeat(48).as_str())
    );

    // 49 chars in translation violates shortest referencing cap (48).
    let es_over = json!({"shared_k": "B".repeat(49)});
    assert!(make(&en_exact.to_string(), &es_over.to_string(), camp.clone()).is_err());

    // 49 chars in default violates shortest referencing cap (48).
    let mut en_over = en_exact.clone();
    en_over["shared_k"] = json!("A".repeat(49));
    assert!(make(&en_over.to_string(), &es_exact.to_string(), camp.clone()).is_err());

    // Extra translation key absent in default locale is rejected.
    let es_extra = json!({"shared_k": "Ok", "ghost_key": "Not in default"});
    assert!(make(&en_exact.to_string(), &es_extra.to_string(), camp.clone()).is_err());

    // Duplicate key in locale JSON is rejected.
    let dup_en = r#"{"story":"A","story":"B","shared_k":"C","m1_intel":"D"}"#;
    assert!(make(dup_en, "{}", camp.clone()).is_err());

    // Non-ASCII, untrimmed, blank, or null locale values are rejected.
    for bad_val in [
        r#"{"story":" leading","shared_k":"Ok","m1_intel":"Ok"}"#,
        r#"{"story":"","shared_k":"Ok","m1_intel":"Ok"}"#,
        r#"{"story":"caf\u00e9","shared_k":"Ok","m1_intel":"Ok"}"#,
        r#"{"story":null,"shared_k":"Ok","m1_intel":"Ok"}"#,
    ] {
        assert!(make(bad_val, "{}", camp.clone()).is_err(), "{bad_val}");
    }
}

#[test]
fn art_wav_and_text_budgets_enforce_exact_boundaries_and_plus_one() {
    let map = tiny().text();
    let scen = solo_scenario_json();
    let en = base_locale_en().to_string();

    // 1. Art pixel budgets: 2M per ZIP, 4M active, 8M installed.
    let img_500k = art::tests::png(1000, 500, [10, 20, 30, 255]);
    let img_1px = art::tests::png(1, 1, [255; 4]);
    let make_art_camp = |id: &str, name: &str, count_500k: usize, extra_1px: bool| {
        let mut camp = minimal_one_mission_campaign();
        let mut art_arr = Vec::new();
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("harbor.map".into(), map.as_bytes().to_vec()),
            ("mission.lua".into(), b"memory.ok = true".to_vec()),
            ("en.json".into(), en.as_bytes().to_vec()),
            ("bay.json".into(), scen.as_bytes().to_vec()),
        ];
        for i in 0..count_500k {
            let aid = format!("img_{i}");
            let path = format!("art_{i}.png");
            art_arr.push(json!({"id": aid, "file": path}));
            files.push((path, img_500k.clone()));
        }
        if extra_1px {
            art_arr.push(json!({"id": "extra", "file": "extra.png"}));
            files.push(("extra.png".into(), img_1px.clone()));
        }
        camp["art"] = Value::Array(art_arr);
        let manifest = minimal_manifest(id, name, camp, vec![]).to_string();
        let mut refs: Vec<(&str, &[u8])> = vec![("mod.json", manifest.as_bytes())];
        for (p, b) in &files {
            refs.push((p.as_str(), b.as_slice()));
        }
        zip(&refs)
    };

    // Exact 2,000,000 px per ZIP succeeds; 2,000,001 px fails.
    let pkg_2m = Arc::new(ModPackage::parse(&make_art_camp("c1", "Camp 1", 4, false)).unwrap());
    assert_eq!(
        pkg_2m.campaign().unwrap().art_pixels(),
        MAX_CAMPAIGN_ART_PIXELS
    );
    assert!(ModPackage::parse(&make_art_camp("c_over", "Camp Over", 4, true)).is_err());

    // Oversized dimensions (1025x1, 1x769) and APNG (acTL chunk) rejected.
    for (label, bad_png) in [
        ("wide", art::tests::png(1025, 1, [255; 4])),
        ("tall", art::tests::png(1, 769, [255; 4])),
        ("apng", {
            let mut p = art::tests::png(4, 4, [255; 4]);
            // Inject an acTL chunk right after signature (8) + IHDR (25) = offset 33.
            let mut actl = Vec::new();
            actl.extend_from_slice(&8u32.to_be_bytes());
            actl.extend_from_slice(b"acTL");
            actl.extend_from_slice(&2u32.to_be_bytes());
            actl.extend_from_slice(&0u32.to_be_bytes());
            actl.extend_from_slice(&0u32.to_be_bytes()); // dummy CRC (rejected before decode)
            p.splice(33..33, actl);
            p
        }),
    ] {
        let mut camp = minimal_one_mission_campaign();
        camp["art"] = json!([{"id": "bad", "file": "bad.png"}]);
        let m = minimal_manifest("bad-art", "Bad Art", camp, vec![]).to_string();
        assert!(
            ModPackage::parse(&zip(&[
                ("mod.json", m.as_bytes()),
                ("harbor.map", map.as_bytes()),
                ("mission.lua", b"memory.ok = true"),
                ("en.json", en.as_bytes()),
                ("bay.json", scen.as_bytes()),
                ("bad.png", &bad_png),
            ]))
            .is_err(),
            "{label}"
        );
    }

    // Active cap: 2x 2M = 4M passes; adding 1px fails resolve().
    let pkg_2m_b = Arc::new(ModPackage::parse(&make_art_camp("c2", "Camp 2", 4, false)).unwrap());
    let pkg_1px = Arc::new(ModPackage::parse(&make_art_camp("c3", "Camp 3", 0, true)).unwrap());
    let mut lib = ModLibrary::single(pkg_2m.clone());
    lib.add(pkg_2m_b.clone()).unwrap();
    assert!(lib.resolve().unwrap().is_some());
    lib.add(pkg_1px).unwrap();
    assert!(lib.resolve().unwrap_err().contains("campaign art"));

    // Installed local library cap: 4x 2M = 8M passes; 5th (+1px) fails import!
    let mut local_lib = ModLibrary::default();
    for i in 1..=4 {
        let bytes = Bytes::from(make_art_camp(
            &format!("loc{i}"),
            &format!("Loc {i}"),
            4,
            false,
        ));
        pollster::block_on(Box::pin(local_lib.import(
            bytes,
            None,
            &mut Work::default(),
        )))
        .unwrap();
    }
    let extra_bytes = Bytes::from(make_art_camp("loc5", "Loc 5", 0, true));
    let why = pollster::block_on(Box::pin(local_lib.import(
        extra_bytes,
        None,
        &mut Work::default(),
    )))
    .unwrap_err();
    assert!(why.contains("campaign art"), "{why}");

    // 2. WAV duration boundary: 120s passes, 120s + 1 frame fails.
    let wav_120s = synthetic_wav(8000, 8000 * 120);
    let wav_over = synthetic_wav(8000, 8000 * 120 + 1);
    let mut camp_wav = minimal_one_mission_campaign();
    camp_wav["cues"] = json!([{"id": "long", "file": "long.wav", "bus": "voice"}]);
    let m_wav = minimal_manifest("wav-ok", "Wav Ok", camp_wav, vec![]).to_string();
    let ok_wav_pkg = ModPackage::parse(&zip(&[
        ("mod.json", m_wav.as_bytes()),
        ("harbor.map", map.as_bytes()),
        ("mission.lua", b"memory.ok = true"),
        ("en.json", en.as_bytes()),
        ("bay.json", scen.as_bytes()),
        ("long.wav", &wav_120s),
    ]))
    .unwrap();
    assert_eq!(ok_wav_pkg.unique_audio_bytes(), wav_120s.len());
    assert!(
        ModPackage::parse(&zip(&[
            ("mod.json", m_wav.as_bytes()),
            ("harbor.map", map.as_bytes()),
            ("mission.lua", b"memory.ok = true"),
            ("en.json", en.as_bytes()),
            ("bay.json", scen.as_bytes()),
            ("long.wav", &wav_over),
        ]))
        .is_err()
    );

    // 3. Text budget: exact 512 KiB per ZIP passes, +1 byte fails; 4x 512 KiB = 2 MiB active passes, +1 fails.
    let pad_locale = |base: &str, target_len: usize| -> Vec<u8> {
        let mut out = base.as_bytes().to_vec();
        assert!(out.len() <= target_len);
        out.resize(target_len, b' ');
        out
    };
    let make_text_camp = |id: &str, name: &str, total_bytes: usize| {
        assert!(total_bytes > scen.len());
        let mut remaining = total_bytes - scen.len();
        let mut locales_arr = Vec::new();
        let mut files: Vec<(String, Vec<u8>)> = vec![
            ("harbor.map".into(), map.as_bytes().to_vec()),
            ("mission.lua".into(), b"memory.ok = true".to_vec()),
            ("bay.json".into(), scen.as_bytes().to_vec()),
        ];
        let tags = ["en", "es", "de", "fr", "it", "pt", "pl", "nl"];
        for (i, tag) in tags.iter().enumerate() {
            if remaining == 0 {
                break;
            }
            let base = if i == 0 { en.as_str() } else { "{}" };
            let take = remaining.min(MAX_LOCALE_BYTES);
            let fname = format!("{tag}.json");
            locales_arr.push(json!({"id": tag, "file": fname}));
            files.push((fname, pad_locale(base, take)));
            remaining -= take;
        }
        assert_eq!(remaining, 0);
        let mut camp = minimal_one_mission_campaign();
        camp["locales"] = Value::Array(locales_arr);
        let manifest = minimal_manifest(id, name, camp, vec![]).to_string();
        let mut refs: Vec<(&str, &[u8])> = vec![("mod.json", manifest.as_bytes())];
        for (p, b) in &files {
            refs.push((p.as_str(), b.as_slice()));
        }
        zip(&refs)
    };

    let t1 = Arc::new(
        ModPackage::parse(&make_text_camp("t1", "Text 1", MAX_CAMPAIGN_TEXT_BYTES)).unwrap(),
    );
    assert_eq!(t1.campaign().unwrap().text_bytes(), MAX_CAMPAIGN_TEXT_BYTES);
    // 512 KiB + 1 byte fails per-ZIP text budget.
    let over_locales = {
        let mut camp = minimal_one_mission_campaign();
        let tags = ["en", "es", "de", "fr", "it", "pt", "pl", "nl"];
        camp["locales"] = Value::Array(
            tags.iter()
                .map(|t| json!({"id": t, "file": format!("{t}.json")}))
                .collect(),
        );
        let manifest = minimal_manifest("t-over", "Text Over", camp, vec![]).to_string();
        let mut owned: Vec<(String, Vec<u8>)> = vec![
            ("harbor.map".into(), map.as_bytes().to_vec()),
            ("mission.lua".into(), b"memory.ok = true".to_vec()),
            ("bay.json".into(), scen.as_bytes().to_vec()),
        ];
        for (i, t) in tags.iter().enumerate() {
            let base = if i == 0 { en.as_str() } else { "{}" };
            owned.push((format!("{t}.json"), pad_locale(base, MAX_LOCALE_BYTES)));
        }
        let mut refs: Vec<(&str, &[u8])> = vec![("mod.json", manifest.as_bytes())];
        for (p, b) in &owned {
            refs.push((p.as_str(), b.as_slice()));
        }
        zip(&refs)
    };
    assert!(ModPackage::parse(&over_locales).is_err());

    // 4x 512 KiB = 2 MiB active passes; 5th fails active resolve().
    let mut tlib = ModLibrary::single(t1);
    for i in 2..=4 {
        tlib.add(Arc::new(
            ModPackage::parse(&make_text_camp(
                &format!("t{i}"),
                &format!("Text {i}"),
                MAX_CAMPAIGN_TEXT_BYTES,
            ))
            .unwrap(),
        ))
        .unwrap();
    }
    assert!(tlib.resolve().unwrap().is_some());
    tlib.add(Arc::new(
        ModPackage::parse(&make_text_camp("t5", "Text 5", scen.len() + en.len())).unwrap(),
    ))
    .unwrap();
    assert!(tlib.resolve().unwrap_err().contains("campaign text"));
}

#[test]
fn dag_requires_and_reserved_objective_rules() {
    let map = tiny().text();
    let scen = solo_scenario_json();
    let en = base_locale_en().to_string();

    let parse_camp = |camp: Value| {
        let m = minimal_manifest("dag-camp", "Dag Camp", camp, vec![]).to_string();
        ModPackage::parse(&zip(&[
            ("mod.json", m.as_bytes()),
            ("harbor.map", map.as_bytes()),
            ("mission.lua", b"memory.ok = true"),
            ("en.json", en.as_bytes()),
            ("m1.json", scen.as_bytes()),
            ("m2.json", scen.as_bytes()),
            ("m3.json", scen.as_bytes()),
        ]))
    };

    // Valid branching DAG: m1 root, m2 explicit branch root [], m3 requires [m1, m2].
    let valid_dag = json!({
        "title": "story",
        "default_locale": "en",
        "locales": [{"id": "en", "file": "en.json"}],
        "missions": [
            {"id": "m1", "mode": "solo", "map": "Harbor", "scenario": "m1.json", "title": "m1_title", "intel": "m1_intel", "objectives": [{"id": "o1", "text": "obj_hold"}]},
            {"id": "m2", "mode": "solo", "map": "Harbor", "scenario": "m2.json", "title": "m2_title", "intel": "m2_intel", "requires": [], "objectives": [{"id": "o2", "text": "obj_clear"}]},
            {"id": "m3", "mode": "solo", "map": "Harbor", "scenario": "m3.json", "title": "m2_title", "intel": "m2_intel", "requires": ["m1", "m2"], "objectives": [{"id": "o3", "text": "obj_clear"}]}
        ]
    });
    let pkg = parse_camp(valid_dag.clone()).unwrap();
    let camp = pkg.campaign().unwrap();
    let mut done = BTreeSet::new();
    assert!(camp.is_mission_unlocked("m1", &done));
    assert!(camp.is_mission_unlocked("m2", &done));
    assert!(!camp.is_mission_unlocked("m3", &done));
    done.insert("m1".into());
    assert!(!camp.is_mission_unlocked("m3", &done));
    done.insert("m2".into());
    assert!(camp.is_mission_unlocked("m3", &done));

    // Forward edge, self-cycle, duplicate edge, missing ID, null requires all rejected.
    for (idx, bad_req) in [
        (0, json!(["m2"])),       // forward edge
        (0, json!(["m1"])),       // self-cycle
        (1, json!(["missing"])),  // unknown mission
        (2, json!(["m1", "m1"])), // duplicate
        (1, json!(null)),         // null
    ] {
        let mut bad = valid_dag.clone();
        bad["missions"][idx]["requires"] = bad_req;
        assert!(parse_camp(bad).is_err());
    }

    // Reserved objective ID `mission_comms` rejected.
    let mut bad_obj = valid_dag;
    bad_obj["missions"][0]["objectives"][0]["id"] = json!("mission_comms");
    assert!(parse_camp(bad_obj).is_err());
}

#[test]
fn mission_map_rejects_preplaced_units_and_strict_scenario_and_owner_map_lookup() {
    let en = base_locale_en().to_string();
    let scen = solo_scenario_json();

    // 1. Mission map with [Units], [Structures], or [Infantry] is rejected.
    for section in [
        "[Units]\n0=Neutral,MTNK,256,10,9,0,Guard\n",
        "[Structures]\n0=Neutral,GAPOWR,256,10,9,0\n",
        "[Infantry]\n0=Neutral,E1,256,10,9,0,Guard,0\n",
    ] {
        let mut bad_map = tiny();
        bad_map.ini.push_str(section);
        let m = minimal_manifest("bad-map", "Bad Map", minimal_one_mission_campaign(), vec![])
            .to_string();
        let why = error(&[
            ("mod.json", m.as_bytes()),
            ("harbor.map", bad_map.text().as_bytes()),
            ("mission.lua", b"memory.ok = true"),
            ("en.json", en.as_bytes()),
            ("bay.json", scen.as_bytes()),
        ]);
        assert!(
            why.contains("[Structures]") || why.contains("[Units]"),
            "{section}: {why}"
        );
    }

    // 2. Mission map with [Terrain] is permitted.
    let mut terrain_map = tiny();
    terrain_map.ini.push_str("[Terrain]\n10011=TREE01\n");
    let m = minimal_manifest(
        "ok-terrain",
        "Ok Terrain",
        minimal_one_mission_campaign(),
        vec![],
    )
    .to_string();
    let camp_pkg = Arc::new(
        ModPackage::parse(&zip(&[
            ("mod.json", m.as_bytes()),
            ("harbor.map", terrain_map.text().as_bytes()),
            ("mission.lua", b"memory.ok = true"),
            ("en.json", en.as_bytes()),
            ("bay.json", scen.as_bytes()),
        ]))
        .unwrap(),
    );

    // 3. Direct owner map lookup ignores later mod overriding merged ModSet::maps.
    let override_m = json!({
        "schema": 1,
        "name": "Map Override",
        "maps": [{"name": "Harbor", "file": "other.map"}]
    })
    .to_string();
    let override_pkg = Arc::new(
        ModPackage::parse(&zip(&[
            ("mod.json", override_m.as_bytes()),
            ("other.map", tiny_3_starts().as_bytes()),
        ]))
        .unwrap(),
    );
    let mut lib = ModLibrary::single(camp_pkg.clone());
    lib.add(override_pkg.clone()).unwrap();
    let set = lib.resolve().unwrap().unwrap();
    // Merged ModSet::maps uses override_pkg's 3-start Harbor, but mission_map returns owner's 2-start Harbor!
    assert_eq!(set.maps[0].entry.starts, 3);
    let (idx, owner_map) = set.mission_map("ok-terrain", "Harbor").unwrap();
    assert_eq!(idx, 0);
    assert_eq!(owner_map.entry.starts, 2);
    assert!(Arc::ptr_eq(owner_map, &camp_pkg.maps[0]));

    // 4. Strict scenario rejections: floats, exponents, building facing, unusable coords, AI on human team.
    for bad_scen in [
        r#"{"houses":[{"id":"crew","role":"human","country":"Americans","team":1.0,"start":0,"credits":500},{"id":"guard","role":"ai","country":"Russians","team":2,"start":1,"credits":300}],"forces":[{"kind":"unit","type":"MTNK","owner":"crew","x":10,"y":9},{"kind":"unit","type":"MTNK","owner":"guard","x":15,"y":14}]}"#,
        r#"{"houses":[{"id":"crew","role":"human","country":"Americans","team":1,"start":0,"credits":1e2},{"id":"guard","role":"ai","country":"Russians","team":2,"start":1,"credits":300}],"forces":[{"kind":"unit","type":"MTNK","owner":"crew","x":10,"y":9},{"kind":"unit","type":"MTNK","owner":"guard","x":15,"y":14}]}"#,
        r#"{"houses":[{"id":"crew","role":"human","country":"Americans","team":1,"start":0,"credits":500},{"id":"guard","role":"ai","country":"Russians","team":2,"start":1,"credits":300}],"forces":[{"kind":"building","type":"GAPOWR","owner":"crew","x":10,"y":9,"facing":0},{"kind":"unit","type":"MTNK","owner":"guard","x":15,"y":14}]}"#,
        r#"{"houses":[{"id":"crew","role":"human","country":"Americans","team":1,"start":0,"credits":500},{"id":"guard","role":"ai","country":"Russians","team":1,"start":1,"credits":300}],"forces":[{"kind":"unit","type":"MTNK","owner":"crew","x":10,"y":9},{"kind":"unit","type":"MTNK","owner":"guard","x":15,"y":14}]}"#,
        r#"{"houses":[{"id":"crew","role":"human","country":"Americans","team":1,"start":0,"credits":500},{"id":"guard","role":"ai","country":"Russians","team":2,"start":1,"credits":300}],"forces":[{"kind":"unit","type":"MTNK","owner":"crew","x":0,"y":0},{"kind":"unit","type":"MTNK","owner":"guard","x":15,"y":14}]}"#,
    ] {
        assert!(
            ModPackage::parse(&zip(&[
                ("mod.json", m.as_bytes()),
                ("harbor.map", tiny().text().as_bytes()),
                ("mission.lua", b"memory.ok = true"),
                ("en.json", en.as_bytes()),
                ("bay.json", bad_scen.as_bytes()),
            ]))
            .is_err(),
            "{bad_scen}"
        );
    }
}

#[test]
fn script_isolation_launch_programs_action_listeners_and_linked_module() {
    let map = tiny().text();
    let scen = solo_scenario_json();
    let en = base_locale_en().to_string();

    let make_provider = |val: i32| {
        let m = json!({
            "schema": 1,
            "id": "camp-lib",
            "version": "1.0",
            "name": "Camp Lib",
            "modules": [{"name": "util", "file": "util.lua"}],
            "exports": {"modules": ["util"]}
        })
        .to_string();
        let src = format!("return {{ wave = {val} }}");
        Arc::new(
            ModPackage::parse(&zip(&[
                ("mod.json", m.as_bytes()),
                ("util.lua", src.as_bytes()),
            ]))
            .unwrap(),
        )
    };

    let prov1 = make_provider(1);
    let camp_manifest = json!({
        "schema": 1,
        "id": "alpha-camp",
        "version": "1.0",
        "name": "Alpha Camp",
        "dependencies": [{"id": "camp-lib", "version": "1.0"}],
        "imports": {"modules": [{"from": "camp-lib", "name": "util", "as": "util"}]},
        "maps": [{"name": "Harbor", "file": "harbor.map"}],
        "scripts": [
            {"file": "ordinary.lua", "events": ["start"]},
            {
                "file": "mission.lua",
                "api_version": 2,
                "hud": true,
                "events": ["start", "mod_action"],
                "mission": true
            }
        ],
        "campaign": minimal_one_mission_campaign()
    })
    .to_string();
    let camp_pkg = Arc::new(
        ModPackage::parse(&zip(&[
            ("mod.json", camp_manifest.as_bytes()),
            ("harbor.map", map.as_bytes()),
            ("ordinary.lua", b"memory.ord = 1"),
            (
                "mission.lua",
                b"local u = require('util') memory.w = u.wave",
            ),
            ("en.json", en.as_bytes()),
            ("bay.json", scen.as_bytes()),
        ]))
        .unwrap(),
    );
    // Consent/declaration counts include BOTH ordinary + dormant mission controller.
    assert_eq!(camp_pkg.script_count(), 2);
    assert_eq!(camp_pkg.info().scripts.gameplay, 2);
    assert_eq!(camp_pkg.mission_script_index(), Some(1));

    let extra_ord = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "Extra Ord",
                    "scripts": [{"file": "o.lua", "events": ["start"]}]
                })
                .to_string()
                .as_bytes(),
            ),
            ("o.lua", b"memory.e = 2"),
        ]))
        .unwrap(),
    );

    let mut lib = ModLibrary::single(prov1);
    lib.add(camp_pkg.clone()).unwrap();
    lib.add(extra_ord).unwrap();
    let set1 = lib.resolve().unwrap().unwrap();

    // ModSet::scripts() excludes the mission controller!
    assert_eq!(set1.scripts().len(), 2);
    let ord_launch = set1.launch_programs_ordinary();
    assert_eq!(ord_launch.scripts.len(), 2);
    assert_eq!(
        ord_launch.script_sources,
        vec![("Alpha Camp".into(), 1), ("Extra Ord".into(), 1)]
    );
    assert!(ord_launch.mission.is_none());

    // Action listener classification: only mission controller listens to mod_action.
    assert!(set1.has_any_action_listener());
    assert!(set1.has_campaign_only_action_listener());

    // Build MissionRuntimeMeta and verify exclusive LaunchPrograms for mission.
    let (_map_idx, map_meta) = set1.mission_map_meta("alpha-camp", "Harbor").unwrap();
    let key = MissionKey {
        owner_id: "alpha-camp".into(),
        owner_version: "1.0".into(),
        owner_zip_sha256: camp_pkg.zip_sha256(),
        mission_id: "bay".into(),
        map_name: "Harbor".into(),
        map_sha256: map_meta.sha256(),
        shared_inputs_digest: set1.shared_inputs_digest(),
    };
    let opening = camp_pkg.campaign().unwrap().missions[0]
        .scenario
        .to_mission_opening();
    let meta = MissionRuntimeMeta::from_opening(key.clone(), &opening, vec!["hold".into()], vec![])
        .unwrap();

    let mission_launch1 = set1
        .launch_programs_for_mission("alpha-camp", "bay", &meta)
        .unwrap();
    assert_eq!(mission_launch1.scripts.len(), 1);
    assert_eq!(mission_launch1.scripts[0].mission_meta(), Some(&meta));
    assert_eq!(
        mission_launch1.script_sources,
        vec![("Alpha Camp".into(), 2)]
    );
    let resolved_m = mission_launch1.mission.as_ref().unwrap();
    assert_eq!(resolved_m.owner_id, "alpha-camp");
    assert_eq!(resolved_m.mission_id, "bay");
    assert_eq!(resolved_m.script_decl_index, 1);
    assert_eq!(resolved_m.key, key);

    // Mismatched shared_inputs_digest is refused before binding.
    let mut bad_meta = meta.clone();
    bad_meta.key.shared_inputs_digest[0] ^= 1;
    assert!(
        set1.launch_programs_for_mission("alpha-camp", "bay", &bad_meta)
            .is_err()
    );

    // Updating the #636 provider changes the linked mission controller digest!
    lib.entries[0].package = make_provider(2);
    let set2 = lib.resolve().unwrap().unwrap();
    let mut meta2 = meta;
    meta2.key.shared_inputs_digest = set2.shared_inputs_digest();
    let mission_launch2 = set2
        .launch_programs_for_mission("alpha-camp", "bay", &meta2)
        .unwrap();
    assert_ne!(
        mission_launch1.scripts[0].digest(),
        mission_launch2.scripts[0].digest()
    );

    // Adding an ordinary mod_action listener flips has_campaign_only_action_listener to false.
    let ord_action_mod = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "Ord Action",
                    "scripts": [{"file": "a.lua", "api_version": 2, "events": ["mod_action"]}]
                })
                .to_string()
                .as_bytes(),
            ),
            ("a.lua", b"memory.a = 1"),
        ]))
        .unwrap(),
    );
    lib.add(ord_action_mod).unwrap();
    let set3 = lib.resolve().unwrap().unwrap();
    assert!(set3.has_any_action_listener());
    assert!(!set3.has_campaign_only_action_listener());

    // Combined MAX_SCRIPTS = 4 counts ordinary + mission controllers: 5th script is rejected.
    let fifth = Arc::new(
        ModPackage::parse(&zip(&[
            (
                "mod.json",
                json!({
                    "schema": 1,
                    "name": "Fifth Script",
                    "scripts": [{"file": "f.lua", "events": ["start"]}]
                })
                .to_string()
                .as_bytes(),
            ),
            ("f.lua", b"memory.f = 1"),
        ]))
        .unwrap(),
    );
    lib.add(fifth).unwrap();
    assert!(lib.resolve().unwrap_err().contains("gameplay scripts"));
}
