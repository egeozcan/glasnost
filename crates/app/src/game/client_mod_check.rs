//! Headless skirmishes for authors (the mod_tool example). Exercise menu
//! actions and real client jobs, including the private mount, sidecars,
//! generated-map handoff and Lua seat, without a window or settings store.

use super::{Client, GenHit, Job, MenuHit, ModChoice, Session, SessionEvent, SetupHit, run_job};
use crate::game::{mod_package::ModPackage, session::content_hash};
use glasnost_sim::rules::Kind;
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;

/// One sampled skirmish. Keep installed names, paths and data out of reports.
#[derive(Debug, Serialize)]
pub struct Sample {
    source: &'static str,
    index: usize,
    map: String,
    seed: u32,
    lua: bool,
    scripts: usize,
    starting_units: [usize; 2],
    start: String,
    ticks: i32,
    state: String,
}

fn finish(c: &mut Client) {
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(Box::pin(run_job(job))));
    }
}

/// Check the first installed map when no fixed maps are included, otherwise
/// every packaged map. Also run the menu's default recipe for each design.
/// Optional country IDs select the human and computer in that order.
pub fn check(
    folder: PathBuf,
    package: ModPackage,
    countries: Option<[&str; 2]>,
) -> Result<Vec<Sample>, String> {
    let mut c = Client::new();
    c.resize((960, 600));
    c.begin_job(Job::Folder(folder));
    finish(&mut c);
    if c.install.is_none() {
        return Err("Cannot prepare the game folder. Choose a working base game.".into());
    }
    run(&mut c, Arc::new(package), countries)
}

fn run(
    c: &mut Client,
    package: Arc<ModPackage>,
    countries: Option<[&str; 2]>,
) -> Result<Vec<Sample>, String> {
    c.select_mod(ModChoice::Loaded(package.clone()));
    finish(c);
    if c.active_mod().is_none() {
        return Err(c.status.clone());
    }
    let install = c.install.as_ref().ok_or("Missing base game")?;
    let installed = install.maps.len();
    let first_id = install.map_hashes.first().cloned();
    let mut seats = [None; 2];
    if let Some(names) = countries {
        for (i, name) in names.into_iter().enumerate() {
            let at = install.setup.countries.iter().position(|id| id == name)
                .ok_or_else(|| format!("Country for seat {} is not offered. Check the ID, registration order and multiplay.", i + 1))?;
            seats[i] = Some(at);
        }
    }

    let mut samples = Vec::new();
    let source = if package.maps.is_empty() {
        "installed"
    } else {
        "maps"
    };
    for i in 0..package.maps.len().max(1) {
        c.menu_press(MenuHit::Skirmish);
        let (index, id) = if let Some(map) = package.maps.get(i) {
            (installed + i, content_hash(&map.bytes))
        } else {
            (0, first_id.clone().ok_or("No installed skirmish map")?)
        };
        c.shell
            .setup
            .as_mut()
            .ok_or("Cannot open setup")?
            .choose_map(index, c.map_list.entries());
        samples.push(
            play(c, source, i + 1, &id, seats)
                .map_err(|why| format!("{source} {}: {why}", i + 1))?,
        );
    }
    for (i, design) in package.generators.iter().enumerate() {
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::OpenMaps);
        c.generation.select_mod_design(i)?;
        c.generate_press(GenHit::Open);
        finish(c);
        let draft = c.generation.draft.as_ref().ok_or_else(|| {
            format!(
                "{}: {}",
                design.name,
                c.generation.error.as_deref().unwrap_or("Missing preview")
            )
        })?;
        let id = content_hash(&draft.map.bytes);
        c.generate_press(GenHit::Use);
        samples.push(
            play(c, "generators", i + 1, &id, seats)
                .map_err(|why| format!("{}: {why}", design.name))?,
        );
    }
    c.select_mod(ModChoice::Remove);
    finish(c);
    if c.active_mod().is_some() {
        return Err(c.status.clone());
    }
    Ok(samples)
}

fn play(
    c: &mut Client,
    source: &'static str,
    index: usize,
    expected: &str,
    seats: [Option<usize>; 2],
) -> Result<Sample, String> {
    let setup = c.shell.setup.as_mut().ok_or("Cannot open setup")?;
    for (slot, country) in setup.slots.iter_mut().zip(seats) {
        slot.country = country;
    }
    // Same fixed seed as web-tests/mods.mjs. The generator has its own seed.
    c.next_seed = 193;
    c.setup_press(SetupHit::Start_);
    finish(c);
    let package = c.active_mod().ok_or("Mod lost during start")?;
    let (lua, art) = (package.ai.is_some(), package.art.is_some());
    let scripts = package.scripts.len();
    let session = c.session.as_mut().ok_or_else(|| c.status.clone())?;
    if session.map_id != expected {
        return Err("The selected layout did not reach the match".into());
    }
    let game = &session.play.game;
    if game.gameplay_script_count() != scripts {
        return Err("Gameplay scripts missing from the skirmish".into());
    }
    if lua
        && !game
            .seats()
            .iter()
            .any(|s| s.choice().script == glasnost_ai::lua::ID)
    {
        return Err("No Lua seat in the skirmish".into());
    }
    let start = game.state_hash();
    // spec: S-0009 and S-0412. Count the two seats' on-map mobile units at spawn.
    let mut starting_units = [0; 2];
    let mut buildings = [false; 2];
    for obj in game.world.objects.values() {
        if obj.on_map
            && let Some(owner) = obj.owner
            && usize::from(owner.0) < starting_units.len()
        {
            let seat = usize::from(owner.0);
            match obj.kind {
                Kind::Vehicle | Kind::Infantry | Kind::Aircraft => starting_units[seat] += 1,
                Kind::Building => buildings[seat] = true,
                _ => {}
            }
        }
    }
    // With no starting force a game can end before the opponent acts.
    for (i, &units) in starting_units.iter().enumerate() {
        if units == 0 && !buildings[i] {
            return Err(format!(
                "Seat {} has no starting units or buildings. Check owners, base_unit, costs and passable ground.",
                i + 1
            ));
        }
    }
    sample_ticks(session)?;
    if art && let Some(why) = session.art_warning() {
        return Err(why.to_owned());
    }
    let game = &session.play.game;
    let sample = Sample {
        source,
        index,
        map: session.map_id.clone(),
        seed: game.replay().setup.seed,
        lua,
        scripts,
        starting_units,
        start,
        ticks: game.replay().ticks,
        state: game.state_hash(),
    };
    c.session_event(SessionEvent::Leave);
    Ok(sample)
}

fn sample_ticks(session: &mut Session) -> Result<(), String> {
    for tick in 1..=90 {
        if session.play.game.outcome().is_some() {
            break;
        }
        session.step();
        // A guarded tick can stop play without ending the match. Keep the
        // underlying error private, as it may include installed game data.
        if session.play.failed.is_some() {
            return Err(format!(
                "Simulation failed at tick {tick}. Check the rules and map."
            ));
        }
        if let Some((_, fault)) = session.play.game.lua_faults().next() {
            return Err(format!("Lua AI: {fault}"));
        }
        if let Some((index, at, fault)) = session.play.game.gameplay_faults().next() {
            return Err(format!("Gameplay script {index} at tick {at}: {fault}"));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::{
        client::generation_tests::files_with_rules,
        mod_package::tests::{tiny, zip},
    };
    use serde_json::json;

    fn client() -> Client {
        let mut c = Client::new();
        c.resize((960, 600));
        // spec: S-0009, S-0412. A base vehicle keeps both seats in the game.
        c.mount(files_with_rules(
            "[General]\nBaseUnit=Cart\n[VehicleTypes]\n0=Cart\n[Cart]\nOwner=East,West\nStrength=50\nCost=100\n[MultiplayerDialogSettings]\nBases=yes\n",
        ));
        finish(&mut c);
        c
    }

    fn sample(files_in_zip: &[(&str, &[u8])]) -> Result<Vec<Sample>, String> {
        let package = ModPackage::parse(&zip(files_in_zip)).unwrap();
        let mut c = client();
        let samples = run(&mut c, Arc::new(package), Some(["West", "East"]))?;
        assert!(c.idle_menu() && c.active_mod().is_none());
        Ok(samples)
    }

    #[test]
    fn a_failed_tick_cannot_pass_as_a_short_match() {
        let mut c = client();
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::Start_);
        finish(&mut c);
        let session = c.session.as_mut().unwrap();
        session.play.failed = Some("private failure detail".into());
        let error = sample_ticks(session).unwrap_err();
        assert!(error.contains("Simulation failed"), "{error}");
        assert!(!error.contains("private"));
    }

    #[test]
    fn checks_each_map_and_each_design_in_manifest_order() {
        let manifest = json!({"schema":1,"name":"Sound",
            "maps":[{"name":"Quartz","file":"a.map"},{"name":"Amber","file":"b.map"}],
            "generators":[{"name":"Bay","file":"a.lua"},{"name":"Inlet","file":"b.lua"}]});
        let a = tiny().text();
        let mut b = tiny();
        b.preview = Some(vec![40; 12]);
        let b = b.text();
        let samples = sample(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("a.map", a.as_bytes()),
            ("b.map", b.as_bytes()),
            ("a.lua", include_bytes!("../../examples/signal_reach/content/crosscurrent.lua")),
            ("b.lua", b"map.require_version(1) for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"),
        ]).unwrap();
        assert_eq!(samples.len(), 4);
        assert_eq!(samples[0].map, content_hash(a.as_bytes()));
        assert_eq!(samples[1].map, content_hash(b.as_bytes()));
        assert_ne!(samples[2].map, samples[3].map);
        assert_eq!(samples[3].source, "generators");
        assert_eq!(samples[3].index, 2);
        assert!(samples.iter().all(|s| s.seed == 193 && !s.lua));
    }

    #[test]
    fn empty_seats_and_skipped_package_art_need_attention() {
        let why = sample(&[
            ("mod.json", br#"{"schema":1,"name":"Empty","rules":["r.jsonc"]}"#),
            ("r.jsonc", br#"{"schema":1,"mode":"patch","sim":{"general":{"economy":{"bases":false,"min_unit_count":0,"unit_count":0}}}}"#),
        ]).unwrap_err();
        assert!(why.contains("no starting units"), "{why}");

        let why = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Art","art":"glasnost-art/pack.json"}"#,
            ),
            (
                "glasnost-art/pack.json",
                br#"{"version":1,"entries":[{"model":"Cart","file":"a.obj"}]}"#,
            ),
            ("glasnost-art/a.obj", b"mtllib missing.mtl"),
        ])
        .unwrap_err();
        assert!(why.contains("glasnost-art entry 1"), "{why}");
    }

    #[test]
    fn gameplay_programs_are_counted_separately_and_reach_live_units() {
        let report = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Tide","scripts":[
                {"file":"a.lua","events":["start"],"units":true},
                {"file":"b.lua","every":1,"units":true}]}"#,
            ),
            ("a.lua", b"unit.set_health(game.units[1], 40)"),
            ("b.lua", b"if game.units[1].health ~= 40 then missing() end"),
        ])
        .unwrap();
        assert_eq!(report.len(), 1);
        assert_eq!(report[0].scripts, 2);
        assert!(!report[0].lua);
        assert_eq!(report[0].ticks, 90);
    }

    #[test]
    fn a_valid_archive_can_fail_during_preview_or_play() {
        for (field, input, expected) in [
            (json!({"ai":"a.lua"}), "memory.x = {}", "Lua AI"),
            (
                json!({"scripts":[{"file":"a.lua","events":["start"],"every":1}]}),
                "missing()",
                "Gameplay script 1 at tick 0: Lua runtime error at line 1",
            ),
            (
                json!({"scripts":[{"file":"a.lua","every":90}]}),
                "missing()",
                "Gameplay script 1 at tick 90: Lua runtime error at line 1",
            ),
            (
                json!({"generators":[{"name":"Bay","file":"a.lua"}]}),
                "return",
                "Mod Bay",
            ),
        ] {
            let mut manifest = field;
            manifest["schema"] = json!(1);
            manifest["name"] = json!("Sound");
            let why = sample(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("a.lua", input.as_bytes()),
            ])
            .unwrap_err();
            assert!(why.contains(expected), "{why}");
        }
    }
}
