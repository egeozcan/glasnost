//! A tiny original theater, two mineral overlays and one existing map.
//! Exercise the full client without a game folder.

use super::*;
use crate::game::session::content_hash;
use glasnost_fmt::{
    mix::{MixWriter, WriteLayout, id_hash},
    tmp::{TmpTile, TmpWriter, WriteTile},
};
use glasnost_ui::setup::SlotKind;
use glasnost_vfs::MemSource;
use std::rc::Rc;

pub(super) fn files() -> Vec<PickedFile> {
    files_with_rules("")
}

pub(super) fn files_with_rules(extra: &str) -> Vec<PickedFile> {
    files_with_listings(extra, false)
}

pub(super) fn files_with_listings(extra: &str, include_solo: bool) -> Vec<PickedFile> {
    files_with_title(extra, include_solo, "North")
}

pub(super) fn files_with_title(extra: &str, include_solo: bool, title: &str) -> Vec<PickedFile> {
    files_with_titles(extra, include_solo, title, None)
}

pub(super) fn files_with_titles(
    extra: &str,
    include_solo: bool,
    title: &str,
    last: Option<&str>,
) -> Vec<PickedFile> {
    use std::fmt::Write as _;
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
        "[Countries]\n0=East\n1=West\n[East]\nMultiplay=yes\n[West]\nMultiplay=yes\n\
         [Clear]\nBuildable=yes\nFoot=1\n[Tiberium]\nFoot=1\n[Water]\nFoot=0\nTrack=0\nWheel=0\n\
         [Tiberiums]\n0=Copper\n1=Ruby\n[Copper]\nValue=5\nImage=1\n[Ruby]\nValue=7\nImage=2\n\
         [Animations]\n0=Flicker\n[OverlayTypes]\n",
    );
    // spec: S-0112 claim 10 (two flat runs identified by the image numbers)
    for i in 0..=102 {
        writeln!(rules, "{i}=Patch{i}").unwrap();
    }
    for i in [27, 102] {
        writeln!(rules, "[Patch{i}]\nTiberium=yes\nCellAnim=Flicker").unwrap();
    }
    use glasnost_convert::map::synth::{MapText, Record, record_bytes};
    let installed = |title: &str| MapText {
        ini: format!(
            "[Basic]\nName={title}\nNewINIFormat=4\n[Map]\nTheater=TEMPERATE\n\
              Size=0,0,40,40\nLocalSize=2,4,36,32\n[Waypoints]\n0=30030\n1=50050\n"
        ),
        terrain: Some(record_bytes(&[Record {
            x: 30,
            y: 30,
            tile: 0,
            sub_tile: 0,
            level: 0,
            ice: 0,
        }])),
        ..Default::default()
    };
    rules.push_str(extra);
    let mut entries = vec![
        (id_hash("rulesmd.ini"), rules.into_bytes()),
        (id_hash("north.map"), installed(title).text().into_bytes()),
    ];
    if include_solo {
        // A map in the original full listing but absent from the lobby.
        let solo = installed(title)
            .text()
            .replace("North", "Solo")
            .replace("1=50050", "");
        // MixWriter sorts IDs as signed integers.
        entries.push((i32::MIN as u32, solo.into_bytes()));
    }
    if let Some(last) = last {
        entries.push((i32::MAX as u32, installed(last).text().into_bytes()));
    }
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
    let bytes = MixWriter {
        layout: WriteLayout::Plain,
        files: entries,
    }
    .write();
    let table = glasnost_fmt::csf::Csf {
        version: 3,
        language: 0,
        unused: 0,
        labels: vec![glasnost_fmt::csf::CsfLabel {
            name: b"North".to_vec(),
            strings: vec![glasnost_fmt::csf::CsfString {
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
            source: Rc::new(MemSource(bytes)),
        },
    ]
}

pub(super) fn finish(c: &mut Client) {
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(run_job(job)));
    }
    c.update(0);
}

pub(super) fn client() -> Client {
    with_file(None)
}

fn with_file(source: Option<Result<String, String>>) -> Client {
    with_options(source, Default::default())
}

fn with_options(source: Option<Result<String, String>>, rules: crate::game::RuleFiles) -> Client {
    let mut c = Client::with_rules(rules);
    c.lua_map = source;
    c.mount(files());
    finish(&mut c);
    assert!(c.install.is_some(), "{}", c.status);
    assert_eq!(c.install.as_ref().unwrap().maps.len(), 1);
    c.menu_press(MenuHit::Skirmish);
    c.setup_press(SetupHit::OpenMaps);
    c
}

pub(super) fn press(c: &mut Client, hit: GenHit) {
    c.setup_press(SetupHit::Generate(hit));
    finish(c);
}

pub(super) fn upload(c: &mut Client) -> Vec<u8> {
    let (frame, images) = c.frame();
    images
        .changed
        .into_iter()
        .find(|i| i.0 == PREVIEW_IMAGE)
        .unwrap_or_else(|| panic!("no preview: {:?}", frame.texts()))
        .3
}

#[test]
fn user_rules_reach_the_generated_map_without_changing_the_preview() {
    // spec: S-0009, S-0401, S-0412. Exercise setup and a field read
    // directly by the simulation independently of the lobby.
    let mut rules = crate::game::RuleFiles::default();
    rules
        .push(
            "setup.jsonc",
            include_str!("../../../../data/synthetic/user-rules/setup.jsonc").into(),
        )
        .unwrap();
    rules
        .push(
            "ore.jsonc",
            r#"{"schema":1,"mode":"patch","sim":{"tiberiums":{"Copper":{"value":39}}}}"#.into(),
        )
        .unwrap();
    let mut c = with_options(None, rules);
    assert_eq!(c.install.as_ref().unwrap().setup.money, 13500);
    press(&mut c, GenHit::Open);
    let draft = content_hash(&c.generation.draft.as_ref().unwrap().map.bytes);
    c.rules_error = Some((1, "Previous map".into()));
    press(&mut c, GenHit::Use);
    assert!(c.rules_error.is_none());
    c.setup_press(SetupHit::Start_);
    finish(&mut c);
    let session = c.session.as_ref().expect("load failed");
    assert_eq!(session.map_id, draft);
    let world = &session.play.game.world;
    assert_eq!(world.houses[0].credits, 13500);
    assert!(!glasnost_sim::econ::setup::crates(world));
    let types = &world.rules().econ.resource.tiberiums;
    assert_eq!(types[0].value, 39);
    assert_eq!(types[1].value, 7);
}

#[test]
fn draft_and_accepted_map_have_separate_caches() {
    let mut c = client();
    let seed = c.next_seed;
    let hashes = c.install.as_ref().unwrap().map_hashes.clone();
    c.typed("North");
    press(&mut c, GenHit::Open);
    let preview = upload(&mut c);
    press(&mut c, GenHit::Use);
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 1);
    assert!(c.shell.picker.query.search.is_empty());
    assert!(upload(&mut c) == preview);
    let first = content_hash(&c.generation.selected.as_ref().unwrap().map.bytes);
    c.setup_press(SetupHit::OpenMaps);
    c.setup_press(SetupHit::PickMap(0));
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 0);
    c.setup_press(SetupHit::PickMap(1));
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 1);
    c.typed("Switch");
    press(&mut c, GenHit::Open);
    press(&mut c, GenHit::Reroll);
    assert!(upload(&mut c) != preview);
    c.key(Key::Escape, true);
    assert!(c.shell.picker.open && !c.generation.open);
    assert_eq!(c.shell.picker.query.search, "Switch");
    assert!(upload(&mut c) == preview);
    assert_eq!(
        content_hash(&c.generation.selected.as_ref().unwrap().map.bytes),
        first
    );
    assert_eq!(c.next_seed, seed);
    let i = c.install.as_ref().unwrap();
    assert_eq!(i.maps.len(), 1);
    assert!(i.map_hashes == hashes);
    c.setup_press(SetupHit::MapsDone);
    c.setup_press(SetupHit::Start_);
    let Some(Job::Start {
        file: MapSource::Generated(bytes),
        seed: game_seed,
        ..
    }) = &c.job
    else {
        panic!("no start")
    };
    assert_eq!(content_hash(bytes), first);
    assert_eq!(*game_seed, seed);
    finish(&mut c);
    assert_eq!(c.session.as_ref().expect("load failed").map_id, first);
}

#[test]
fn replacing_a_draft_invalidates_use_and_trims_the_new_map() {
    let mut c = client();
    press(&mut c, GenHit::Open);
    let first = upload(&mut c);
    press(&mut c, GenHit::Use);
    assert!(first == upload(&mut c));
    c.shell.setup.as_mut().unwrap().slots[3].kind = SlotKind::Ai;
    c.shell.setup.as_mut().unwrap().slots[1].start = Some(3);
    c.setup_press(SetupHit::OpenMaps);
    c.typed("Switch");
    press(&mut c, GenHit::Open);
    press(&mut c, GenHit::Starts(-1));
    press(&mut c, GenHit::Use);
    assert!(c.generation.open);
    assert!(
        c.frame()
            .0
            .texts()
            .contains(&"Choose Preview to see this layout")
    );
    press(&mut c, GenHit::Preview);
    let replacement = upload(&mut c);
    assert!(first != replacement);
    press(&mut c, GenHit::Use);
    assert!(replacement == upload(&mut c));
    assert_eq!(c.map_list.entries().len(), 2);
    assert_eq!(c.map_list.entries()[1].starts, 2);
    assert_eq!(c.shell.picker.query.search, "Switch");
    let setup = c.shell.setup.as_ref().unwrap();
    assert_eq!(setup.slots[3].kind, SlotKind::Closed);
    assert!(setup.slots[1].start.is_none());
    c.mount(files());
    finish(&mut c);
    assert!(c.generation.selected.is_none());
    assert_eq!(c.map_list.entries().len(), 1);
    assert_eq!(c.shell.setup.as_ref().unwrap().map, 0);
    assert_eq!(c.previews.kept(), 0);
}

#[test]
fn stale_completion_and_late_keys_do_not_disturb_the_next_job() {
    let mut c = client();
    c.setup_press(SetupHit::Generate(GenHit::Open));
    let job = c.job.take().unwrap();
    let before = c.generation.seed.clone();
    c.typed("abc");
    c.set_mobile_text("341");
    c.key(Key::Backspace, true);
    c.key(Key::Escape, true);
    c.generate_press(GenHit::Reroll);
    assert!(c.generation.open && c.busy() && c.job.is_none());
    assert_eq!(c.generation.seed, before);
    c.mount(files());
    c.done(pollster::block_on(run_job(job)));
    assert!(c.busy() && matches!(c.job, Some(Job::Mount(_))));
    assert!(c.generation.draft.is_none());
    finish(&mut c);
    assert!(!c.busy() && c.generation.selected.is_none() && !c.generation.open);
    press(&mut c, GenHit::Open);
    assert!(c.generation.draft.is_some());
}

#[test]
fn invalid_custom_and_snow_cancel_leave_an_installed_map_playable() {
    let mut c = with_file(Some(Ok("while true do end".into())));
    let expected = c.install.as_ref().unwrap().map_hashes[0].clone();
    press(&mut c, GenHit::Open);
    assert!(c.frame().0.texts().join(" ").contains("instruction limit"));
    assert!(c.generation.draft.is_none());
    assert!(c.vfs.is_some());
    press(&mut c, GenHit::Design(1));
    press(&mut c, GenHit::Theater(1));
    press(&mut c, GenHit::Preview);
    assert_eq!(
        c.generation.draft.as_ref().unwrap().map.info.facts.theater,
        "Snow"
    );
    press(&mut c, GenHit::Back);
    c.setup_press(SetupHit::MapsDone);
    c.setup_press(SetupHit::Start_);
    assert!(matches!(
        c.job,
        Some(Job::Start {
            file: MapSource::Installed(_),
            ..
        })
    ));
    finish(&mut c);
    assert_eq!(c.session.as_ref().unwrap().map_id, expected);
}

#[test]
fn keyboard_custom_file_and_mobile_seed_edits() {
    let source = include_str!("../../../../docs/dev/lua-mapgen.md")
        .split_once("```lua")
        .unwrap()
        .1
        .split_once("```")
        .unwrap()
        .0;
    let mut c = with_file(Some(Ok(source.to_string())));
    fn tab_to(c: &mut Client, hit: GenHit) {
        for _ in 0..24 {
            let _ = c.frame();
            c.key(Key::Tab, true);
            if c.setup_focus.at == Some(SetupHit::Generate(hit)) {
                return;
            }
        }
        panic!("no stop for {hit:?}");
    }
    tab_to(&mut c, GenHit::Open);
    c.key(Key::Enter, true);
    finish(&mut c);
    assert!(c.generation.draft.is_some());
    tab_to(&mut c, GenHit::Design(1));
    c.key(Key::Right, true);
    assert!(c.frame().0.texts().contains(&"Switchyard"));
    c.key(Key::Left, true);
    tab_to(&mut c, GenHit::Starts(1));
    c.key(Key::Right, true);
    tab_to(&mut c, GenHit::Seed);
    assert_eq!(c.active_text(), Some((MAP_SEED_FIELD, "42".into())));
    assert_eq!(c.active_text_max_len(), Some(10));
    c.key(Key::Backspace, true);
    c.typed("294967296");
    c.key(Key::Enter, true);
    assert!(!c.busy());
    assert!(c.frame().0.texts().join(" ").contains("4294967295"));
    press(&mut c, GenHit::Seed);
    c.set_mobile_text("42a94 967296");
    c.apply_mobile_edit(1, "5");
    assert_eq!(c.active_text(), Some((MAP_SEED_FIELD, "4294967295".into())));
    c.key(Key::Enter, true);
    finish(&mut c);
    tab_to(&mut c, GenHit::Use);
    c.key(Key::Enter, true);
    assert!(!c.shell.picker.open);
    let entry = &c.map_list.entries()[1];
    assert_eq!(entry.starts, 5);
    assert_eq!(entry.label, "Custom #4294967295");
    let id = content_hash(&c.generation.selected.as_ref().unwrap().map.bytes);
    c.setup_press(SetupHit::Start_);
    finish(&mut c);
    assert_eq!(c.session.as_ref().unwrap().map_id, id);
}

#[test]
fn native_worker_can_load_the_palette_once_and_reuse_it() {
    use crate::game::native_jobs::tests::loader;
    let (mut loader, rx) = loader();
    let mut c = client();
    for (hit, cold) in [(GenHit::Open, true), (GenHit::Reroll, false)] {
        c.setup_press(SetupHit::Generate(hit));
        assert!(matches!(&c.job, Some(Job::Generate { vfs, .. }) if vfs.is_some() == cold));
        loader.dispatch(&mut c);
        assert!(c.busy() && c.vfs.is_some());
        loader.finish(
            &mut c,
            rx.recv_timeout(std::time::Duration::from_secs(30)).unwrap(),
        );
        assert!(!c.busy() && c.generation.draft.is_some());
    }
}

#[test]
fn desktop_file_is_bounded_and_can_change_between_launches() {
    use crate::game::load_lua_map;
    let dir = std::env::temp_dir().join(format!("glasnost-mapgen-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    assert!(load_lua_map(dir.to_str().unwrap()).is_err());
    let path = dir.join("design.lua");
    let read = || load_lua_map(path.to_str().unwrap());
    let mut c = with_file(Some(read()));
    press(&mut c, GenHit::Open);
    assert!(
        c.frame()
            .0
            .texts()
            .join(" ")
            .contains("cannot read Lua map")
    );
    assert!(c.generation.draft.is_none());
    press(&mut c, GenHit::Design(1));
    press(&mut c, GenHit::Preview);
    assert!(c.generation.draft.is_some());
    std::fs::write(&path, [0xff_u8, 0]).unwrap();
    assert!(read().is_err());
    std::fs::write(&path, vec![b' '; glasnost_mapgen::SOURCE_LIMIT + 1]).unwrap();
    assert!(read().is_err());
    let mut maps = Vec::new();
    for radius in [1, 6] {
        let code = format!(
            "map.require_version(1) map.disc(0,0,{radius},'water') map.start(20,0) map.start(-20,0)"
        );
        std::fs::write(&path, code).unwrap();
        let mut c = with_file(Some(read()));
        press(&mut c, GenHit::Open);
        press(&mut c, GenHit::Starts(-1));
        press(&mut c, GenHit::Starts(-1));
        press(&mut c, GenHit::Preview);
        maps.push(upload(&mut c));
    }
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    assert!(maps[0] != maps[1]);
}

#[test]
fn short_screen_tab_keeps_generator_controls_visible() {
    let mut c = client();
    c.resize((320, 280));
    press(&mut c, GenHit::Open);
    let _ = c.frame();
    assert!(c.scroll_metrics.overflows());
    for expected in [
        GenHit::Design(1),
        GenHit::Starts(1),
        GenHit::Size(1),
        GenHit::Theater(1),
        GenHit::Seed,
        GenHit::ClearSeed,
        GenHit::Reroll,
        GenHit::Preview,
        GenHit::Use,
        GenHit::Back,
    ] {
        c.key(Key::Tab, true);
        let _ = c.frame();
        let target = SetupHit::Generate(expected);
        assert_eq!(c.setup_focus.at, Some(target));
        let logical = c.setup_focus.rect(&c.setup_targets).unwrap();
        let visible = c
            .setup_targets
            .rect_of(&target)
            .expect("focused control must be visible");
        assert_eq!(
            (visible.y, visible.h),
            (logical.y, logical.h),
            "{expected:?}"
        );
    }
}

#[test]
fn touch_generator_from_picker_through_soft_keyboard_to_setup() {
    use super::mobile_tests::{drag, tap_ui};
    let safe = SafeArea {
        top: 16,
        left: 18,
        right: 12,
        bottom: 20,
    };
    for (size, keyboard) in [((360, 620), 290), ((852, 393), 200)] {
        let mut c = client();
        c.resize(size);
        c.set_insets(safe, 0);
        c.shell.picker.typing = false;
        let _ = c.frame();
        let control = |c: &Client, h| {
            c.setup_targets
                .rect_of(&SetupHit::Generate(h))
                .unwrap_or_else(|| panic!("missing {h:?} on {size:?}"))
        };
        let open = control(&c, GenHit::Open);
        tap_ui(&mut c, open, 100);
        finish(&mut c);
        let _ = c.frame();
        assert!(c.generation.draft.is_some());
        if c.scroll_metrics.overflows() {
            let vp = c.ui_scale().rect(c.scroll_metrics.viewport);
            drag(
                &mut c,
                Point::new(vp.x + 20, vp.bottom() - 3),
                Point::new(vp.x + 20, vp.y + 3),
                200,
            );
            assert!(c.screen_scroll > 0);
            assert_eq!(c.shell.picker.scroll_px, 0);
        }
        let field = control(&c, GenHit::Seed);
        tap_ui(&mut c, field, 550);
        c.set_insets(safe, keyboard);
        let _ = c.frame();
        let done = c.keyboard_done_rect().expect("keyboard Preview");
        let field = control(&c, GenHit::Seed);
        assert!(field.y >= safe.top && field.bottom() <= done.y);
        assert!(done.bottom() <= size.1 - keyboard);
        assert_eq!(c.enter_key_hint(), "done");
        c.set_mobile_text("404");
        assert!(c.generation.draft.is_none());
        tap_ui(&mut c, done, 750);
        c.set_insets(safe, 0);
        finish(&mut c);
        let _ = c.frame();
        assert!(c.active_text().is_none());
        let accept = control(&c, GenHit::Use);
        tap_ui(&mut c, accept, 970);
        assert!(!c.shell.picker.open && !c.generation.open);
        assert_eq!(c.map_list.entries()[1].label, "Switchyard #404");
    }
}

#[test]
fn generated_preview_remaps_minimap_roles_and_restores_auto() {
    // spec: S-0009 claims 24 and 25. Local picker changes must preserve the
    // original packed RGB and numbered start markers.
    use crate::game::mod_package::tests::zip;

    let package = zip(&[
        ("mod.json", br#"{"schema":1,"name":"Palettes","client_only":true,"tilesets":"tilesets.json"}"#),
        ("tilesets.json", br#"{"schema":1,"biomes":[
            {"id":"alpha","name":"Alpha","ambiance":{"minimap_colors":{"clear":[8,72,16],"water":[24,40,208]}}},
            {"id":"beta","name":"Beta","ambiance":{"minimap_colors":{"clear":[232,104,24],"water":[84,4,36]}}}
        ]}"#),
    ]);
    let mut c = Client::new();
    c.resize((960, 600));
    c.lua_map = Some(Ok("map.require_version(1) map.rect(-3,-3,3,3,'water') \
         map.start(20,0) map.start(-20,0) map.start(0,20) map.start(0,-20)"
        .into()));
    c.startup_mod = Some(ModLibrary::single(Arc::new(
        ModPackage::parse(&package).unwrap(),
    )));
    c.mount(files());
    finish(&mut c);
    c.menu_press(MenuHit::Skirmish);
    c.setup_press(SetupHit::OpenMaps);
    press(&mut c, GenHit::Open);
    let original = c.generation.draft.as_ref().unwrap().map.clone();
    assert!(original.info.marks.is_some());
    let auto = upload(&mut c);
    let packed = original.info.preview.as_ref().unwrap().decode();
    assert!(auto == maps::preview_rgba(&packed).rgba);

    let mut first = None;
    for (clear, water) in [
        ([8u8, 72, 16], [24u8, 40, 208]),
        ([232, 104, 24], [84, 4, 36]),
    ] {
        press(&mut c, GenHit::Biome(1));
        let draft = &c.generation.draft.as_ref().unwrap().map;
        assert!(draft.bytes == original.bytes);
        assert_eq!(draft.hash, content_hash(&original.bytes));
        assert_eq!(draft.info.marks, original.info.marks);
        let decoded = c.previews.decoded(maps::DRAFT);
        let n = decoded.h as usize / 2;
        // The middle of the pond, clear ground, and the 3:1 shoreline.
        let pixel =
            |x: usize| decoded.rgba.as_chunks::<4>().0[(n + x) * decoded.w as usize + 2 * (n + x)];
        assert_eq!(pixel(0), [water[0], water[1], water[2], 255]);
        assert_eq!(pixel(10), [clear[0], clear[1], clear[2], 255]);
        let edge = [0, 1, 2].map(|i| ((3 * u16::from(water[i]) + u16::from(clear[i])) / 4) as u8);
        assert_eq!(pixel(3), [edge[0], edge[1], edge[2], 255]);
        let expected = decoded.rgba.clone();
        let uploaded = upload(&mut c);
        assert!(uploaded == expected && uploaded != auto);
        if let Some(alpha) = &first {
            assert_ne!(&uploaded, alpha);
        } else {
            first = Some(uploaded);
        }
    }

    press(&mut c, GenHit::Biome(1));
    assert!(upload(&mut c) == auto);
    press(&mut c, GenHit::Biome(1));
    press(&mut c, GenHit::Use);
    assert!(upload(&mut c) == first.unwrap());
    let accepted = &c.generation.selected.as_ref().unwrap().map;
    assert!(accepted.bytes == original.bytes);
    assert_eq!(accepted.hash, original.hash);
    assert_eq!(accepted.info.marks, original.info.marks);
}

#[test]
fn missing_lua_biome_warns_once_and_uses_stock_with_or_without_tilesets() {
    use crate::game::mod_package::tests::zip;

    let unrelated = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Ash","client_only":true,"tilesets":"tilesets.json"}"#,
        ),
        (
            "tilesets.json",
            br#"{"schema":1,"biomes":[{"id":"ash","name":"Ash"}]}"#,
        ),
    ]);
    for (request, tilesets, font) in [
        (true, false, true),
        (true, true, true),
        (true, false, false),
        (false, false, true),
    ] {
        let mut c = Client::new();
        c.resize((960, 600));
        let selection = if request { "map.biome('missing')" } else { "" };
        c.lua_map = Some(Ok(format!(
            "map.require_version(1) {selection} for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"
        )));
        if tilesets {
            c.startup_mod = Some(ModLibrary::single(Arc::new(
                ModPackage::parse(&unrelated).unwrap(),
            )));
        }
        let mut install = files();
        if font {
            // spec: S-0005, S-0213. The game reads the status font from a mounted archive.
            let archive = MixWriter {
                layout: WriteLayout::Plain,
                files: vec![(
                    id_hash("game.fnt"),
                    glasnost_fmt::fnt::synthetic_font().write(),
                )],
            };
            install.push(PickedFile {
                path: "expandmd01.mix".into(),
                source: Rc::new(MemSource(archive.write())),
            });
        }
        c.mount(install);
        finish(&mut c);
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::OpenMaps);
        press(&mut c, GenHit::Open);
        press(&mut c, GenHit::Use);
        c.setup_press(SetupHit::Start_);
        finish(&mut c);
        let session = c.session.as_ref().unwrap();
        assert_eq!(session.play.status_font.is_some(), font);
        assert!(session.resolved_biome_trace().is_none());
        assert!(session.loaded.custom_radar_colours.is_empty());
        let message = "Selected biome 'missing'";
        assert_eq!(
            session
                .loaded
                .map_warnings
                .iter()
                .filter(|w| w.contains(message))
                .count(),
            usize::from(request)
        );
        assert_eq!(
            session.play.visible_messages().matches(message).count(),
            usize::from(request && font)
        );
        c.session_event(SessionEvent::Leave);
        assert_eq!(c.status.contains(message), request && !font);
    }
}

#[test]
fn manual_and_lua_biomes_do_not_credit_a_same_slug_generator_binding() {
    use crate::game::{mod_package::tests::zip, mod_tileset::BiomeBindingKind};

    let package = zip(&[
        ("mod.json", br#"{"schema":1,"name":"Ash","client_only":true,"tilesets":"tilesets.json"}"#),
        ("tilesets.json", br#"{"schema":1,"biomes":[{"id":"ash","name":"Ash"}],"generator_bindings":{"Custom":"ash"}}"#),
    ]);
    for lua in [true, false] {
        let mut c = Client::new();
        c.resize((960, 600));
        let selection = if lua { "map.biome('ash')" } else { "" };
        c.lua_map = Some(Ok(format!(
            "map.require_version(1) {selection} for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"
        )));
        c.startup_mod = Some(ModLibrary::single(Arc::new(
            ModPackage::parse(&package).unwrap(),
        )));
        c.mount(files());
        finish(&mut c);
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::OpenMaps);
        press(&mut c, GenHit::Open);
        let auto = c.generation.draft.as_ref().unwrap();
        assert_eq!(auto.generator_binding.is_none(), lua);
        if !lua {
            press(&mut c, GenHit::Biome(1));
        }
        press(&mut c, GenHit::Use);
        c.setup_press(SetupHit::Start_);
        finish(&mut c);
        let trace = c.session.as_ref().unwrap().resolved_biome_trace().unwrap();
        assert_eq!(
            trace.binding_kind_and_key.0,
            BiomeBindingKind::ExplicitUiOrLua
        );
        assert_eq!(trace.declaring_provider, None);
        assert_eq!(trace.biome_id.as_str(), "ash");
    }
}

#[test]
fn generator_biome_override_preserves_map_bytes_and_updates_preview() {
    use crate::game::mod_package::tests::zip;

    let biomes_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Biome Pack","client_only":true,"tilesets":"tilesets.json"}"#,
        ),
        (
            "tilesets.json",
            br#"{"schema":1,"biomes":[
                {"id":"alpha","name":"Alpha","ambiance":{"ground_tint":[1.8,0.4,0.4]}},
                {"id":"beta","name":"Beta","ambiance":{"ground_tint":[0.4,0.4,1.8]}}
            ]}"#,
        ),
    ]);
    let mut c = Client::new();
    c.resize((960, 600));
    c.lua_map = Some(Ok(
        "map.require_version(1)\nmap.biome('alpha')\nmap.start(20,0)\nmap.start(-20,0)\nmap.start(0,20)\nmap.start(0,-20)"
            .into(),
    ));
    c.startup_mod = Some(ModLibrary::single(Arc::new(
        ModPackage::parse(&biomes_zip).unwrap(),
    )));
    c.mount(files());
    finish(&mut c);
    assert!(c.active_mod().is_some(), "{}", c.status);

    c.menu_press(MenuHit::Skirmish);
    c.setup_press(SetupHit::OpenMaps);
    press(&mut c, GenHit::Open);
    let draft_a = c.generation.draft.as_ref().expect("draft from lua");
    let map_hash = content_hash(&draft_a.map.bytes);
    assert_eq!(
        draft_a.auto_biome.as_ref().map(|b| b.as_str()),
        Some("alpha")
    );
    assert_eq!(
        draft_a.map.biome.as_ref().map(|b| b.as_str()),
        Some("alpha")
    );

    // Decode & capture PREVIEW_IMAGE RGBA for Lua Auto ("alpha").
    c.decode_preview();
    let (_, imgs_a) = c.frame();
    let preview_a = imgs_a
        .changed
        .iter()
        .find(|(id, ..)| *id == maps::PREVIEW_IMAGE)
        .expect("uploaded alpha preview")
        .3
        .clone();

    // Step to Alpha (index 1), then Beta (index 2): .map bytes MUST stay identical!
    press(&mut c, GenHit::Biome(2));
    let draft_b = c.generation.draft.as_ref().expect("draft preserved");
    assert_eq!(content_hash(&draft_b.map.bytes), map_hash);
    assert_eq!(
        draft_b.auto_biome.as_ref().map(|b| b.as_str()),
        Some("alpha")
    );
    assert_eq!(draft_b.map.biome.as_ref().map(|b| b.as_str()), Some("beta"));
    c.decode_preview();
    let (_, imgs_b) = c.frame();
    let preview_b = imgs_b
        .changed
        .iter()
        .find(|(id, ..)| *id == maps::PREVIEW_IMAGE)
        .expect("uploaded beta preview")
        .3
        .clone();
    assert_ne!(
        preview_a, preview_b,
        "beta biome must change preview pixels"
    );

    // Step back to Auto (index 0): restores Lua auto_biome ("alpha") on identical .map bytes!
    press(&mut c, GenHit::Biome(-2));
    let draft_auto = c.generation.draft.as_ref().expect("draft still preserved");
    assert_eq!(content_hash(&draft_auto.map.bytes), map_hash);
    assert_eq!(
        draft_auto.map.biome.as_ref().map(|b| b.as_str()),
        Some("alpha")
    );
    c.decode_preview();
    let (_, imgs_auto) = c.frame();
    let preview_auto = imgs_auto
        .changed
        .iter()
        .find(|(id, ..)| *id == maps::PREVIEW_IMAGE)
        .expect("restored alpha preview")
        .3
        .clone();
    assert_eq!(preview_auto, preview_a);

    // Select Beta again and accept: accepted map keeps Beta biome & identical .map hash.
    press(&mut c, GenHit::Biome(2));
    press(&mut c, GenHit::Use);
    let selected = c.generation.selected.as_ref().expect("accepted map");
    assert_eq!(content_hash(&selected.map.bytes), map_hash);
    assert_eq!(
        selected.map.biome.as_ref().map(|b| b.as_str()),
        Some("beta")
    );

    // Packaged mod generator calling map.biome(...) MUST fail cleanly!
    let pkg_gen_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Pkg Gen","generators":[{"name":"Bad","file":"gen.lua"}]}"#,
        ),
        (
            "gen.lua",
            b"map.require_version(1)\nmap.biome('alpha')\nmap.start(20,0)\nmap.start(-20,0)\nmap.start(0,20)\nmap.start(0,-20)",
        ),
    ]);
    let mut c2 = Client::new();
    c2.resize((960, 600));
    c2.startup_mod = Some(ModLibrary::single(Arc::new(
        ModPackage::parse(&pkg_gen_zip).unwrap(),
    )));
    c2.mount(files());
    finish(&mut c2);
    c2.menu_press(MenuHit::Skirmish);
    c2.setup_press(SetupHit::OpenMaps);
    press(&mut c2, GenHit::Open);
    assert!(c2.generation.draft.is_none());
    assert!(
        c2.generation
            .error
            .as_deref()
            .is_some_and(|e| e.contains("map.biome")),
        "packaged generator calling map.biome() must fail with map.biome diagnostic, got {:?}",
        c2.generation.error
    );
}
