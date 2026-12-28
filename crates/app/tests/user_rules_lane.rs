//! Opt-in checks on a locally supplied game. No pack values, files,
//! snapshots or paths are logged. Screens are only for the generated
//! Free Pack example and stay in the ignored local lane.
#![cfg(not(target_arch = "wasm32"))]

use glasnost_app::game::RuleFiles;
use glasnost_app::game::client::{Client, Job, run_job};
use glasnost_app::game::play::Button;
use glasnost_convert::game::{LoadOptions, load_with_rules};
use glasnost_rules::jsonc;
use glasnost_rules::layers::Layers;
use glasnost_sim::rules::Kind;
use glasnost_sim::targeting::{self, ClickOn, Modifiers};
use glasnost_sim::world::HouseId;
use glasnost_sim::{orders, save, tick};
use glasnost_ui::geom::Point;
use glasnost_ui::menu::MenuHit;
use glasnost_ui::setup::SetupHit;
use glasnost_ui::shell::Screen;
use pollster::block_on;

const SETUP: &str = include_str!("../../../data/synthetic/user-rules/setup.jsonc");
const PATCH: &str = include_str!("../../../data/synthetic/user-rules/free-pack.jsonc");
const DUEL: &str = include_str!("../../../data/synthetic/user-rules/duel.jsonc");

// Keep the job and map import futures off the test thread's stack. Both
// hold large intermediate values during a debug build of the loader.
fn run(c: &mut Client) {
    while let Some(job) = c.job.take() {
        c.done(block_on(Box::pin(run_job(job))));
    }
}

fn menu(texts: &[&str]) -> Client {
    let path = std::env::var_os("GLASNOST_GAME_DIR").expect("set GLASNOST_GAME_DIR");
    let mut files = RuleFiles::default();
    for text in texts {
        assert!(files.push("local.jsonc", (*text).to_owned()).is_ok());
    }
    let mut c = Client::with_rules(files);
    c.resize((1280, 800));
    c.begin_job(Job::Folder(path.into()));
    run(&mut c);
    assert!(c.install.is_some(), "could not prepare install");
    c
}

fn shot(c: &mut Client, name: &str) {
    let out = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../local-lane/user-rules");
    std::fs::create_dir_all(&out).unwrap();
    let rgba = c.frame_rgba();
    let (w, h) = c.size;
    let png = glasnost_app::mapview::png::png(w as u32, h as u32, &rgba);
    std::fs::write(out.join(format!("{name}.png")), png).unwrap();
}

fn play(c: &mut Client, screen: Option<&str>) {
    let click = |c: &mut Client, p: Point| {
        c.pointer_moved(p);
        c.pointer_down(Button::Left, p);
        c.pointer_up(Button::Left, p, Modifiers::default());
    };
    let _ = c.frame();
    let r = c.menu_targets.rect_of(&MenuHit::Skirmish).unwrap();
    click(c, Point::new(r.x + r.w / 2, r.y + r.h / 2));
    assert_eq!(c.shell.screen, Screen::Setup);
    let _ = c.frame();
    if let Some(name) = screen {
        shot(c, name);
    }
    let r = c.setup_targets.rect_of(&SetupHit::Start_).unwrap();
    c.next_seed = 42;
    click(c, Point::new(r.x + r.w / 2, r.y + r.h / 2));
    run(c);
    assert_eq!(c.shell.screen, Screen::Game);
    let game = &c.session.as_ref().unwrap().play.game;
    assert!(game.replay().rules_hash == game.world.rules().hash);
}

// spec: S-0004, S-0005, S-0006, S-0308, S-0412. Exercise an installed YR
// archive without any predetermined type name, count or stock value.
#[test]
#[ignore = "local lane: needs GLASNOST_GAME_DIR"]
fn installed_rules_export_reload_and_patch() {
    let mut c = menu(&[]);
    let map = c.install.as_ref().unwrap().maps[0].0.file;
    let vfs = c.vfs.as_mut().unwrap();
    let load = |vfs: &mut glasnost_vfs::Vfs, files: &RuleFiles| {
        let bytes = block_on(vfs.read(&map)).unwrap();
        let inputs = block_on(Box::pin(load_with_rules(
            vfs,
            bytes,
            "local".into(),
            Layers::PLAY_FIXES,
            LoadOptions::for_play(),
            files,
        )))
        .inputs;
        let r = inputs
            .resolved
            .unwrap_or_else(|_| panic!("map resolution failed"));
        (r, inputs.import)
    };
    let default = RuleFiles::default();
    let (before, import) = load(vfs, &default);
    let text = import.export_rules(&before);
    drop(import);
    let mut files = RuleFiles::default();
    assert!(files.push("snapshot.jsonc", text.clone()).is_ok());
    let (after, import) = load(vfs, &files);
    assert!(import.export_rules(&after) == text);
    drop(import);
    for (kind, names) in &before.ruleset.registries {
        if kind != "smudges" && !names.is_empty() {
            assert!(after.ruleset.registries.get(kind) == Some(names));
        }
    }
    // Discover an armed vehicle locally. Copy its prior loadout, change
    // the original's price and remove only the original's named weapon.
    let (id, unit) = before
        .ruleset
        .sim
        .vehicles
        .iter()
        .find(|(_, u)| u.primary.is_some() && u.combat.weapon_slots.is_none())
        .expect("this test needs one vehicle with a named primary weapon");
    let key = jsonc::write(&jsonc::string(id));
    let patch = r#"{"schema":1,"mode":"patch","sim":{"vehicles":{
        "LocalVariant":{"$copy":ID},ID:{"cost":155,"primary":null}
    }}}"#
        .replace("ID", &key);
    let mut changes = RuleFiles::default();
    assert!(changes.push("changes.jsonc", patch.clone()).is_ok());
    let (modified, _) = load(vfs, &changes);
    assert!(modified.ruleset.sim.vehicles["LocalVariant"] == *unit);
    assert!(modified.ruleset.sim.vehicles[id].primary.is_none());
    assert!(modified.ruleset.sim.vehicles[id].cost == Some(155));
    drop(c);
    let mut reloaded = menu(&[&text, &patch, SETUP]);
    play(&mut reloaded, None);
    let world = reloaded.session.as_ref().unwrap().play.world();
    assert!(world.houses[0].credits == 13500);
    assert!(!glasnost_sim::econ::setup::crates(world));
    assert!(
        world
            .rules()
            .vehicles
            .iter()
            .any(|u| u.name == *id && u.cost == 155 && u.primary.is_none())
    );
    assert!(
        world
            .rules()
            .vehicles
            .iter()
            .any(|u| u.name == "LocalVariant" && u.primary == unit.primary)
    );
}

// spec: S-0009, S-0213, S-0214, S-0308, S-0412. Start both examples
// through the actual menu, including media and saves.
#[test]
#[ignore = "local lane: GLASNOST_GAME_DIR must point at the generated Free Pack"]
fn free_pack_examples_are_playable() {
    let mut patched = menu(&[SETUP, PATCH]);
    play(&mut patched, Some("setup"));
    let s = patched.session.as_ref().unwrap();
    let world = s.play.world();
    assert_eq!(world.houses[0].credits, 13500);
    let r = world.rules();
    assert_eq!(
        r.infantry.iter().find(|u| u.name == "MEWARD").unwrap().cost,
        155
    );
    assert!(
        r.infantry
            .iter()
            .find(|u| u.name == "MEARC")
            .unwrap()
            .primary
            .is_none()
    );
    let art = |name| {
        let i = r.vehicles.iter().position(|u| u.name == name).unwrap();
        &s.loaded.import.arts[&(glasnost_convert::kinds::Kind::Vehicles, i)]
    };
    assert_eq!(art("MESKIFF").image, art("LANTERN").image);
    assert!(art("LANTERN").icon.is_some());
    assert_eq!(art("MESKIFF").icon, art("LANTERN").icon);
    let old = world.rules_arc();
    drop(patched);

    let mut c = menu(&[SETUP, PATCH, DUEL]);
    play(&mut c, Some("duel-setup"));
    for n in 1..=6 {
        c.update(n * 1000);
    }
    shot(&mut c, "duel");
    let session = c.session.as_ref().unwrap();
    // spec: S-0103 claims 10 and 15. Both houses use the same art.
    // They must have different remaps in the world and on the radar.
    let loaded = &session.loaded;
    let colours = |index: usize| {
        use glasnost_app::mapview::build::{owner_definition, owner_radar_colour};
        let owner = &loaded.options.slots[index].0;
        (
            owner_definition(&loaded.import, &loaded.options, owner).0,
            owner_radar_colour(&loaded.import, &loaded.options, owner, [5, 6, 5]),
        )
    };
    let (a, radar_a) = colours(0);
    let (b, radar_b) = colours(1);
    assert_ne!(a, b);
    assert_ne!(radar_a, radar_b);
    let game = &session.play.game;
    let replay = save::Replay::from_bytes(&game.replay().to_bytes()).unwrap();
    let play_back = |rules| {
        glasnost_ai::game::Game::run_replay(
            &replay,
            rules,
            &session.loaded.map,
            game.world.catalogue.clone().unwrap(),
            |_| {},
        )
    };
    assert!(replay.ticks > 0);
    assert_eq!(
        play_back(game.world.rules_arc()).unwrap().state_hash(),
        game.state_hash()
    );
    assert!(matches!(
        play_back(old.clone()),
        Err(save::SaveError::RulesMismatch { .. })
    ));
    let w = &mut c.session.as_mut().unwrap().play.game.world;
    assert_eq!(w.rules().country_names, ["Frost", "Ember"]);
    assert_eq!(w.rules().vehicles.len(), 1);
    assert_eq!(w.rules().vehicles[0].name, "Lance");
    assert!(w.rules().infantry.is_empty());
    let bytes = save::save(w);
    let tiles = w.catalogue.clone().unwrap();
    let restored = save::load(&bytes, w.rules_arc(), tiles.clone()).unwrap();
    assert_eq!(save::state_hash(w), save::state_hash(&restored));
    assert!(matches!(
        save::load(&bytes, old, tiles),
        Err(save::SaveError::RulesMismatch { .. })
    ));

    let mut actors = Vec::new();
    for player in [HouseId(0), HouseId(1)] {
        let u = w
            .objects
            .values()
            .find(|o| o.owner == Some(player) && o.kind == Kind::Vehicle && o.on_map)
            .expect("each player must have a mobile unit");
        let (id, pos) = (u.id, u.pos);
        let mut dest = pos.cell();
        dest.x += 3;
        let response = targeting::click(w, player, &[id], ClickOn::Cell(dest), Default::default());
        assert!(!response.orders.is_empty());
        for order in response.orders {
            assert!(orders::issue(w, player, order));
        }
        actors.push((id, pos));
    }
    for _ in 0..60 {
        tick::step(w);
    }
    for (id, pos) in actors {
        assert_ne!(w.obj(id).unwrap().pos, pos);
    }
}
