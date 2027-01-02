//! Headless skirmishes for authors (the mod_tool example). Exercise menu
//! actions and real client jobs, including the private mount, sidecars,
//! generated-map handoff and Lua seat, without a window or settings store.

use super::{
    Client, GenHit, Job, MenuHit, ModChoice, ModLibrary, ModSet, Session, SessionEvent, SetupHit,
    run_job,
};
use crate::game::{
    mod_package::{Metadata, ModInput, ModPackage},
    play::fault_text,
    session::content_hash,
};
use glasnost_sim::{
    econ::{production::available_credits, setup::credits_setting},
    rules::Kind,
    world::HouseId,
};
use serde::Serialize;
use std::path::PathBuf;
use std::sync::Arc;

#[path = "client_mod_explain.rs"]
mod explain;
pub use explain::Explanation;

/// Manifest name and optional metadata for one package in a selection.
#[derive(Debug, Serialize)]
pub struct PackageReport {
    /// Display name from the manifest.
    pub name: String,
    /// Optional metadata, compatibility, and dependency declarations.
    #[serde(flatten)]
    pub metadata: Metadata,
}

/// The same ordered, validated ZIPs, budgets and winner selection used by the manager.
pub struct Selection(Arc<ModSet>);

/// Inputs for every skirmish. A design's recipe has its own seed.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    /// Human and computer IDs in seat order, or the menu's Random choices.
    pub countries: Option<[&'a str; 2]>,
    /// Match seed.
    pub seed: u32,
    /// Maximum simulation ticks per sample. A match can end earlier.
    pub ticks: u32,
}

impl Default for Options<'_> {
    fn default() -> Self {
        // Preserve the original checker and browser fixtures.
        Self {
            countries: None,
            seed: 193,
            ticks: 90,
        }
    }
}

impl Selection {
    /// Parse each ZIP and check their combined limits without mounting a game.
    pub fn read(paths: &[String]) -> Result<Self, String> {
        Self::resolve(&ModLibrary::read_files(paths)?)
    }

    /// Parse mixed `.zip` archives and unpacked mod folders in exact argument order
    /// without mounting a game.
    pub fn read_inputs(inputs: &[ModInput]) -> Result<Self, String> {
        Self::resolve(&ModLibrary::read_inputs(inputs)?)
    }

    fn resolve(library: &ModLibrary) -> Result<Self, String> {
        library
            .resolve()?
            .map(Self)
            .ok_or_else(|| "Choose at least one mod ZIP".into())
    }

    /// The original name for a single ZIP, or the number of enabled ZIPs.
    pub fn name(&self) -> &str {
        self.0.name()
    }

    /// Manifest names in load order, without local paths.
    pub fn names(&self) -> Vec<&str> {
        self.0.packages.iter().map(|p| p.name()).collect()
    }

    /// The same non-blocking notices shown before Apply.
    pub fn notices(&self) -> &[String] {
        &self.0.overrides
    }

    /// Optional per-package metadata in load order, present when any selected mod declares
    /// optional metadata, compatibility, or dependency fields.
    pub fn metadata(&self) -> Option<Vec<PackageReport>> {
        if self.0.packages.iter().all(|p| p.metadata().is_empty()) {
            return None;
        }
        Some(
            self.0
                .packages
                .iter()
                .map(|p| PackageReport {
                    name: p.name().to_owned(),
                    metadata: p.metadata().clone(),
                })
                .collect(),
        )
    }

    /// Start one game per effective layout, including each design's preview.
    pub fn check(&self, folder: PathBuf, options: Options<'_>) -> Result<Vec<Sample>, String> {
        self.run(&mut mount(folder)?, options)
    }

    fn run(&self, c: &mut Client, options: Options<'_>) -> Result<Vec<Sample>, String> {
        if !(1..=1_000_000).contains(&options.ticks) {
            return Err("Use --ticks between 1 and 1000000".into());
        }
        self.visit(c, |c, target| play(c, target, options))
    }
}

const MAX_SAMPLE_LOGS: usize = 64;

/// A selected layout's content ID and position in the effective list.
#[derive(Debug, Serialize)]
struct Target {
    source: &'static str,
    index: usize,
    map: String,
    #[serde(skip)]
    preview_logs: Vec<String>,
}

/// One sampled skirmish. Keep installed names, paths and data out of reports.
#[derive(Debug, Serialize)]
pub struct Sample {
    #[serde(flatten)]
    target: Target,
    rules_hash: String,
    seed: u32,
    lua: bool,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    named_ais: Vec<String>,
    scripts: usize,
    script_activations: Vec<u64>,
    credits_setting: i32,
    starting_credits: [i32; 2],
    starting_units: [usize; 2],
    starting_buildings: [usize; 2],
    start: String,
    ticks: i32,
    state: String,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    logs: Vec<String>,
}

fn finish(c: &mut Client) {
    while let Some(job) = c.job.take() {
        c.done(pollster::block_on(Box::pin(run_job(job))));
    }
}

/// Check a single already parsed archive with the default seed and duration.
pub fn check(
    folder: PathBuf,
    package: ModPackage,
    countries: Option<[&str; 2]>,
) -> Result<Vec<Sample>, String> {
    let mut library = ModLibrary::default();
    library.add(Arc::new(package))?;
    Selection::resolve(&library)?.check(
        folder,
        Options {
            countries,
            ..Options::default()
        },
    )
}

fn mount(folder: PathBuf) -> Result<Client, String> {
    let mut c = Client::new();
    c.resize((960, 600));
    c.begin_job(Job::Folder(folder));
    finish(&mut c);
    if c.install.is_none() {
        return Err("Cannot prepare the game folder. Choose a working base game.".into());
    }
    Ok(c)
}

impl Selection {
    // Use the same setup and preview controls for simulation and rule inspection.
    // The visitor returns to the menu after each sample.
    fn visit<T>(
        &self,
        c: &mut Client,
        mut sample: impl FnMut(&mut Client, Target) -> Result<T, String>,
    ) -> Result<Vec<T>, String> {
        let package = &self.0;
        if let Some(pack) = c.active_pack() {
            package.check_target(pack)?;
        }
        c.select_mod(ModChoice::Apply(package.clone()));
        finish(c);
        if c.active_mod().is_none() {
            return Err(c.status.clone());
        }
        let install = c.install.as_ref().ok_or("Missing base game")?;
        let installed = install.maps.len();
        let first_id = install.map_hashes.first().cloned();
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
                sample(
                    c,
                    Target {
                        source,
                        index: i + 1,
                        map: id,
                        preview_logs: Vec::new(),
                    },
                )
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
            let preview_logs: Vec<String> = draft
                .logs
                .iter()
                .take(MAX_SAMPLE_LOGS)
                .map(|line| format!("mapgen: {line}"))
                .collect();
            c.generate_press(GenHit::Use);
            samples.push(
                sample(
                    c,
                    Target {
                        source: "generators",
                        index: i + 1,
                        map: id,
                        preview_logs,
                    },
                )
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
}

fn play(c: &mut Client, mut target: Target, options: Options<'_>) -> Result<Sample, String> {
    let install = c.install.as_ref().ok_or("Missing base game")?;
    let mut seats = [None; 2];
    if let Some(names) = options.countries {
        for (i, name) in names.into_iter().enumerate() {
            let at = install.setup.countries.iter().position(|id| id == name)
                .ok_or_else(|| format!("Country for seat {} is not offered. Check the ID, registration order and multiplay.", i + 1))?;
            seats[i] = Some(at);
        }
    }

    let package = c.active_mod().ok_or("Mod lost during start")?;
    let has_legacy_ai = package.ai.is_some();
    let named_ais = package.ai_names();
    let primary_script = if has_legacy_ai {
        glasnost_ai::lua::ID
    } else if !named_ais.is_empty() {
        glasnost_ai::scripts::MOD_ID_BASE
    } else {
        glasnost_sim::world::AiSeat::DEFAULT_SCRIPT
    };
    let setup = c.shell.setup.as_mut().ok_or("Cannot open setup")?;
    for (slot, country) in setup.slots.iter_mut().zip(seats) {
        slot.country = country;
    }
    setup.slots[1].ai.script = primary_script;
    c.next_seed = options.seed;
    c.setup_press(SetupHit::Start_);
    finish(c);
    let package = c.active_mod().ok_or("Mod lost during start")?;
    let (lua, art) = (
        package.ai.is_some() || !package.ais.is_empty(),
        !package.art.is_empty(),
    );
    let scripts = package.scripts.len();
    let session = c.session.as_mut().ok_or_else(|| c.status.clone())?;
    if session.map_id != target.map {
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
            .any(|s| glasnost_ai::scripts::is_lua_script(s.choice().script))
    {
        return Err("No Lua seat in the skirmish".into());
    }
    let start = game.state_hash();
    // spec: S-0009 and S-0412. Count the two seats' on-map mobile units at spawn.
    let mut starting_units = [0; 2];
    let mut starting_buildings = [0; 2];
    // spec: S-0404 claim 4, S-0412 claim 2. Balances can include unspent unit budget.
    let credits_setting = credits_setting(&game.world);
    let starting_credits = [0, 1].map(|seat| available_credits(&game.world, HouseId(seat)));
    for obj in game.world.objects.values() {
        if obj.on_map
            && let Some(owner) = obj.owner
            && usize::from(owner.0) < starting_units.len()
        {
            let seat = usize::from(owner.0);
            match obj.kind {
                Kind::Vehicle | Kind::Infantry | Kind::Aircraft => starting_units[seat] += 1,
                Kind::Building => starting_buildings[seat] += 1,
                _ => {}
            }
        }
    }
    // With no starting force a game can end before the opponent acts.
    for (i, &units) in starting_units.iter().enumerate() {
        if units == 0 && starting_buildings[i] == 0 {
            return Err(format!(
                "Seat {} has no starting units or buildings. Check owners, base_unit, costs and passable ground.",
                i + 1
            ));
        }
    }
    let mut logs = std::mem::take(&mut target.preview_logs);
    logs.truncate(MAX_SAMPLE_LOGS);
    session
        .play
        .capture_script_logs(MAX_SAMPLE_LOGS.saturating_sub(logs.len()));
    sample_ticks(session, options.ticks)?;
    logs.extend(session.play.take_captured_script_logs());
    if art && let Some(why) = session.art_warning() {
        return Err(why.to_owned());
    }
    let game = &session.play.game;
    let mut sample = Sample {
        target,
        rules_hash: game.world.rules().hash.clone(),
        seed: game.replay().setup.seed,
        lua,
        named_ais: named_ais.clone(),
        scripts,
        script_activations: game.gameplay_activations().to_vec(),
        credits_setting,
        starting_credits,
        starting_units,
        starting_buildings,
        start,
        ticks: game.replay().ticks,
        state: game.state_hash(),
        logs,
    };
    c.session_event(SessionEvent::Leave);
    let extra_start = usize::from(!has_legacy_ai);
    for (idx, name) in named_ais.iter().enumerate().skip(extra_start) {
        let script_id = glasnost_ai::scripts::MOD_ID_BASE + idx as u8;
        c.menu_press(MenuHit::Skirmish);
        let setup = c.shell.setup.as_mut().ok_or("Cannot open setup")?;
        setup.slots[1].ai.script = script_id;
        c.next_seed = options.seed;
        c.setup_press(SetupHit::Start_);
        finish(c);
        let session = c.session.as_mut().ok_or_else(|| c.status.clone())?;
        if session.map_id != sample.target.map {
            c.session_event(SessionEvent::Leave);
            return Err("The selected layout did not reach the match".into());
        }
        if !session
            .play
            .game
            .seats()
            .iter()
            .any(|s| s.choice().script == script_id)
        {
            c.session_event(SessionEvent::Leave);
            return Err(format!("Named AI {name} did not reach the skirmish"));
        }
        session
            .play
            .capture_script_logs(MAX_SAMPLE_LOGS.saturating_sub(sample.logs.len()));
        let res = sample_ticks(session, options.ticks);
        sample.logs.extend(session.play.take_captured_script_logs());
        c.session_event(SessionEvent::Leave);
        res.map_err(|why| format!("Named AI {name}: {why}"))?;
    }
    Ok(sample)
}

fn sample_ticks(session: &mut Session, ticks: u32) -> Result<(), String> {
    for tick in 1..=ticks {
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
        if let Some((house, fault)) = session.play.game.lua_faults().next() {
            let fault = fault_text(
                fault,
                session.play.game.lua_fault_location(house).as_deref(),
            );
            return Err(format!("Lua AI: {fault}"));
        }
        if let Some((index, at, fault)) = session.play.game.gameplay_faults().next() {
            let fault = fault_text(
                fault,
                session.play.game.gameplay_fault_location(index).as_deref(),
            );
            let source = session
                .play
                .script_sources
                .get(index - 1)
                .map(|(name, local)| format!("{name} / script {local}: "))
                .unwrap_or_default();
            let detail = session
                .play
                .game
                .gameplay_fault_detail(index)
                .map(|d| format!(" ({d})"))
                .unwrap_or_default();
            return Err(format!(
                "{source}Gameplay script {index} at tick {at}: {fault}{detail}"
            ));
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
        let samples = Selection::resolve(&ModLibrary::single(Arc::new(package)))?.run(
            &mut c,
            Options {
                countries: Some(["West", "East"]),
                ..Options::default()
            },
        )?;
        assert!(c.idle_menu() && c.active_mod().is_none());
        Ok(samples)
    }

    fn patch(name: &str, sim: serde_json::Value) -> Arc<ModPackage> {
        let manifest = json!({"schema":1,"name":name,"rules":["p.jsonc"]});
        let rules = json!({"schema":1,"mode":"patch","sim":sim});
        Arc::new(
            ModPackage::parse(&zip(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("p.jsonc", rules.to_string().as_bytes()),
            ]))
            .unwrap(),
        )
    }

    #[test]
    fn explanations_identify_same_named_templates_from_distinct_providers() {
        let mut library = ModLibrary::default();
        for (id, money) in [("early", 5000), ("late", 7000)] {
            let manifest = json!({"schema":1,"id":id,"name":id,"version":"1",
                "exports":{"rules":[{"name":"setup","file":"setup.jsonc"}]}});
            let patch =
                json!({"schema":1,"mode":"patch","sim":{"general":{"economy":{"money":money}}}});
            library
                .add(Arc::new(
                    ModPackage::parse(&zip(&[
                        ("mod.json", manifest.to_string().as_bytes()),
                        ("setup.jsonc", patch.to_string().as_bytes()),
                    ]))
                    .unwrap(),
                ))
                .unwrap();
        }
        let manifest = json!({"schema":1,"name":"Combined",
            "dependencies":[{"id":"early","version":"1"},{"id":"late","version":"1"}],
            "imports":{"rules":[{"from":"early","name":"setup"},{"from":"late","name":"setup"}]}});
        library
            .add(Arc::new(
                ModPackage::parse(&zip(&[("mod.json", manifest.to_string().as_bytes())])).unwrap(),
            ))
            .unwrap();
        let selection = Selection::resolve(&library).unwrap();
        let explanations = selection
            .explain_with(&mut client(), "sim.general.economy.money")
            .unwrap();
        let explanation = json!(explanations[0]);
        assert_eq!(explanation["history"][0]["layer"], "early:setup");
        assert_eq!(explanation["history"][1]["layer"], "late:setup");
        assert_eq!(explanation["value"], 7000);
    }

    #[test]
    fn checks_and_explanations_agree_in_both_load_orders() {
        // spec: S-0412, S-0404. Observe both the option and actual house balances.
        let money = |name, n| {
            patch(
                name,
                json!({"general":{"economy":{
                    "money":n, "min_money":1000, "max_money":20000, "money_increment":500
                }}}),
            )
        };
        let mut library = ModLibrary::single(money("Low", 5000));
        library.add(money("High", 7000)).unwrap();
        let mut hashes = Vec::new();
        for (first, last, expected) in [("Low", "High", 7000), ("High", "Low", 5000)] {
            let mods = Selection::resolve(&library).unwrap();
            assert_eq!(mods.names(), [first, last]);
            let mut c = client();
            let query = "sim.general.economy.money";
            let explanations = mods.explain_with(&mut c, query).unwrap();
            assert!(c.idle_menu() && c.active_mod().is_none());
            let explanation = json!(explanations[0]);
            assert_eq!(explanation["value"], expected);
            assert_eq!(
                explanation["history"][0]["layer"],
                format!("{first} - Rules 1 p.jsonc")
            );
            assert_eq!(explanation["history"][0]["effective"], false);
            assert_eq!(
                explanation["history"][1]["layer"],
                format!("{last} - Rules 1 p.jsonc")
            );
            assert_eq!(explanation["history"][1]["effective"], true);
            let options = Options {
                seed: u32::MAX,
                ticks: 3,
                countries: Some(["West", "East"]),
            };
            let samples = mods.run(&mut c, options).unwrap();
            assert_eq!(samples[0].seed, u32::MAX);
            assert_eq!(samples[0].ticks, 3);
            assert_eq!(samples[0].credits_setting, expected);
            assert_eq!(samples[0].starting_credits, [expected; 2]);
            assert_eq!(samples[0].rules_hash, explanation["rules_hash"]);
            assert_eq!(samples[0].target.map, explanation["map"]);
            hashes.push(samples[0].rules_hash.clone());
            assert!(c.idle_menu() && c.active_mod().is_none());
            library.entries.swap(0, 1);
        }
        assert_ne!(hashes[0], hashes[1]);
    }

    #[test]
    fn explains_a_field_removed_with_its_parent_and_then_restored() {
        let beach = |name, value| patch(name, json!({"land_types":{"beach":value}}));
        let query = "sim.land_types.beach.track";
        let mut library = ModLibrary::single(beach("Initial", json!({"track":"90%"})));
        library.add(beach("Clear", json!(null))).unwrap();
        let explain = |library: &ModLibrary| {
            let mods = Selection::resolve(library).unwrap();
            json!(mods.explain_with(&mut client(), query).unwrap()[0])
        };
        let removed = explain(&library);
        assert!(removed["value"].is_null());
        assert_eq!(removed["history"][1]["action"], "removed");
        assert_eq!(removed["history"][1]["effective"], true);
        library
            .add(beach("Restore", json!({"track":"88%"})))
            .unwrap();
        let restored = explain(&library);
        assert_eq!(restored["value"], "88%");
        assert_eq!(restored["history"][0]["value"], "90%");
        assert_eq!(restored["history"][1]["action"], "removed");
        assert_eq!(restored["history"][1]["effective"], false);
        assert_eq!(restored["history"][2]["effective"], true);
    }

    #[test]
    fn explains_dotted_ids_and_field_removals_without_dumping_sections() {
        let mut library = ModLibrary::single(patch(
            "Copy",
            json!({
                "vehicles":{"New.Cart":{"$copy":"Cart","sight":8}}
            }),
        ));
        library
            .add(patch(
                "Clear",
                json!({"vehicles":{"New.Cart":{"sight":null}}}),
            ))
            .unwrap();
        let mods = Selection::resolve(&library).unwrap();
        let explain = |query| mods.explain_with(&mut client(), query);
        let answers = explain("sim.vehicles.New.Cart.sight").unwrap();
        let removed = json!(answers[0]);
        assert_eq!(
            removed["path"],
            json!(["sim", "vehicles", "New.Cart", "sight"])
        );
        assert!(removed["value"].is_null());
        let last = removed["history"].as_array().unwrap().last().unwrap();
        assert_eq!(last["action"], "removed");
        assert_eq!(last["effective"], true);
        assert!(last["layer"].as_str().unwrap().starts_with("Clear"));
        let inherited = explain("sim.vehicles.New.Cart.cost").unwrap();
        assert_eq!(json!(inherited[0])["value"], 100);
        let base = explain("sim.vehicles.Cart.cost").unwrap();
        assert_eq!(
            json!(base[0])["history"],
            json!([{"layer": "Base game or map", "action": "base", "effective": true, "value": 100}])
        );
        for query in [
            "sim.vehicles.New.Cart",
            "sim.vehicles.New.Cart.oops",
            "sim.",
            "types.vehicles.Cart",
        ] {
            assert!(explain(query).is_err(), "{query}");
        }
    }

    #[test]
    fn a_late_timer_is_idle_in_the_default_sample_and_faults_on_request() {
        let zip = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Late","scripts":[{"file":"late.lua","every":91}]}"#,
            ),
            ("late.lua", b"missing()"),
        ]);
        let mut library =
            ModLibrary::single(patch("Base", json!({"vehicles":{"Cart":{"sight":8}}})));
        library
            .add(Arc::new(ModPackage::parse(&zip).unwrap()))
            .unwrap();
        let selection = Selection::resolve(&library).unwrap();
        let mut c = client();
        let short = selection.run(&mut c, Options::default()).unwrap();
        assert_eq!(short[0].script_activations, [0]);
        let error = selection
            .run(
                &mut c,
                Options {
                    ticks: 91,
                    ..Options::default()
                },
            )
            .unwrap_err();
        assert!(
            error.contains("Late / script 1") && error.contains("at tick 91"),
            "{error}"
        );
    }

    #[test]
    fn merged_lists_sample_only_the_last_map_or_design_of_each_title() {
        let mut library = ModLibrary::default();
        let mut expected = String::new();
        for (name, title, pixel) in [("First", "Quartz", 10), ("Last", "quartz", 20)] {
            let mut map = tiny();
            map.preview = Some(vec![pixel; 12]);
            let text = map.text();
            expected = content_hash(text.as_bytes());
            let manifest = json!({"schema":1, "name":name,
                "maps":[{"name":title,"file":"a.map"}],
                "generators":[{"name":title,"file":"a.lua"}]});
            let script = if pixel == 10 {
                "return"
            } else {
                "map.require_version(1) for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"
            };
            library
                .add(Arc::new(
                    ModPackage::parse(&zip(&[
                        ("mod.json", manifest.to_string().as_bytes()),
                        ("a.map", text.as_bytes()),
                        ("a.lua", script.as_bytes()),
                    ]))
                    .unwrap(),
                ))
                .unwrap();
        }
        let mods = Selection::resolve(&library).unwrap();
        assert_eq!(mods.notices().len(), 2);
        let result = mods
            .run(
                &mut client(),
                Options {
                    ticks: 1,
                    ..Options::default()
                },
            )
            .unwrap();
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].target.map, expected);
        assert_eq!(result[1].target.source, "generators");
        let matches = mods
            .explain_with(&mut client(), "sim.vehicles.Cart.cost")
            .unwrap();
        assert_eq!(matches.len(), 2);
        for (e, s) in matches.iter().zip(result) {
            assert_eq!(json!(e)["map"], s.target.map);
            assert_eq!(json!(e)["rules_hash"], s.rules_hash);
        }
    }

    #[test]
    fn a_failed_tick_cannot_pass_as_a_short_match() {
        let mut c = client();
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::Start_);
        finish(&mut c);
        let session = c.session.as_mut().unwrap();
        session.play.failed = Some("private failure detail".into());
        let error = sample_ticks(session, 90).unwrap_err();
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
        assert_eq!(samples[0].target.map, content_hash(a.as_bytes()));
        assert_eq!(samples[1].target.map, content_hash(b.as_bytes()));
        assert_ne!(samples[2].target.map, samples[3].target.map);
        assert_eq!(samples[3].target.source, "generators");
        assert_eq!(samples[3].target.index, 2);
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
        assert_eq!(report[0].script_activations, [1, 90]);
        assert_eq!(report[0].starting_buildings, [0, 0]);
        assert_eq!(report[0].rules_hash.len(), 64);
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

    #[test]
    fn shared_module_runs_in_every_host_and_reports_the_original_failing_line() {
        let manifest = json!({
            "schema":1, "name":"Consumer",
            "dependencies":[{"id":"base","version":"1"}],
            "imports":{"modules":[{"from":"base","name":"tools.probe","as":"probe"}]},
            "ai":"ai.lua", "ais":[{"name":"Sidekick","file":"side.lua"}],
            "scripts":[{"file":"first.lua","events":["start"]},{"file":"second.lua","events":["start"],"api_version":2}],
            "generators":[{"name":"Bay","file":"bay.lua"}]
        });
        let consumer = Arc::new(ModPackage::parse(&zip(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("ai.lua", b"local f = require('probe') f('legacy')"),
            ("side.lua", b"local f = require('probe') f('named')"),
            ("first.lua", b"local f = require('probe') f('first')"),
            ("second.lua", b"local f = require('probe') f('second')"),
            ("bay.lua", b"map.require_version(1) local f = require('probe') f('design') for _,p in ipairs(map.ring(55)) do map.start(p.x,p.y) end"),
        ])).unwrap());
        let check = |fail: &str| {
            let module = format!(
                "return function(role)\n if role == '{fail}' then\n missing()\n end\n if map then map.log(role) else game.log(role) end\nend"
            );
            let provider = ModPackage::parse(&zip(&[
                (
                    "mod.json",
                    br#"{"schema":1,"id":"base","name":"Library","version":"1",
                    "modules":[{"name":"tools.probe","file":"probe.lua"}],
                    "exports":{"modules":["tools.probe"]}}"#,
                ),
                ("probe.lua", module.as_bytes()),
            ]))
            .unwrap();
            let mut library = ModLibrary::single(Arc::new(provider));
            library.add(consumer.clone()).unwrap();
            Selection::resolve(&library).unwrap().run(
                &mut client(),
                Options {
                    ticks: 20,
                    ..Options::default()
                },
            )
        };
        let samples = check("none").unwrap();
        assert_eq!(samples.len(), 2);
        for role in ["legacy", "named", "first", "second", "design"] {
            assert!(
                samples[1].logs.iter().any(|line| line.ends_with(role)),
                "{role}"
            );
        }
        for (role, label) in [
            ("legacy", "Lua AI"),
            ("named", "Sidekick"),
            ("second", "Gameplay script 2"),
            ("design", "Bay"),
        ] {
            let err = check(role).unwrap_err();
            assert!(
                err.contains(label) && err.contains("base:tools.probe line 3"),
                "{err}"
            );
        }
    }

    #[test]
    fn check_rejects_mismatched_target_game_and_exposes_metadata() {
        let free_only = zip(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Free Pack Mod","id":"fp-mod","version":"1.0.0","target_game":"free","rules":["p.jsonc"]}"#,
            ),
            (
                "p.jsonc",
                br#"{"schema":1,"mode":"patch","sim":{"vehicles":{"Cart":{"sight":8}}}}"#,
            ),
        ]);
        let pkg = Arc::new(ModPackage::parse(&free_only).unwrap());
        let selection = Selection::resolve(&ModLibrary::single(pkg)).unwrap();
        let meta = selection.metadata().unwrap();
        assert_eq!(meta.len(), 1);
        assert_eq!(meta[0].name, "Free Pack Mod");
        assert_eq!(meta[0].metadata.id.as_deref(), Some("fp-mod"));
        assert_eq!(meta[0].metadata.version.as_deref(), Some("1.0.0"));
        assert_eq!(
            meta[0].metadata.target_game,
            crate::game::mod_package::TargetGame::Free
        );

        // Synthetic client() install is Yuri's Revenge, so a Free Pack mod is refused.
        let mut c = client();
        let err = selection.run(&mut c, Options::default()).unwrap_err();
        assert!(
            err.contains("Free Pack Mod targets Free Pack, not Yuri's Revenge."),
            "{err}"
        );
        assert!(c.idle_menu() && c.active_mod().is_none());

        // A legacy mod with no metadata returns None from Selection::metadata().
        let legacy = Selection::resolve(&ModLibrary::single(patch(
            "Plain",
            json!({"vehicles":{"Cart":{"sight":8}}}),
        )))
        .unwrap();
        assert!(legacy.metadata().is_none());
    }

    #[test]
    fn check_exercises_every_declared_named_ai_and_preserves_legacy_json() {
        // Legacy mod without `ais` omits `named_ais` from JSON output.
        let legacy = sample(&[
            ("mod.json", br#"{"schema":1,"name":"Legacy","ai":"a.lua"}"#),
            ("a.lua", b"memory.n = (memory.n or 0) + 1"),
        ])
        .unwrap();
        assert!(legacy[0].lua);
        assert!(legacy[0].named_ais.is_empty());
        assert!(json!(legacy[0]).get("named_ais").is_none());

        // Multiple named AIs (with a generator as well): all pass and are listed.
        let multi = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Duo","ais":[{"name":"Alpha","file":"a.lua"},{"name":"Beta","file":"b.lua"}],"generators":[{"name":"Bay","file":"g.lua"}]}"#,
            ),
            ("a.lua", b"memory.tag = 'a'"),
            ("b.lua", b"memory.tag = 'b'"),
            (
                "g.lua",
                b"map.require_version(1) for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end",
            ),
        ])
        .unwrap();
        assert_eq!(multi.len(), 2);
        assert!(
            multi
                .iter()
                .all(|s| s.lua && s.named_ais == ["Alpha", "Beta"])
        );

        // Runtime fault in `ais[1]` (second named AI) is caught by `mod_tool check`.
        let err_second = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"SecondFault","ais":[{"name":"Good","file":"ok.lua"},{"name":"Broken","file":"bad.lua"}]}"#,
            ),
            ("ok.lua", b"memory.ok = 1"),
            ("bad.lua", b"memory.bad = {}"),
        ])
        .unwrap_err();
        assert!(
            err_second.contains("Broken") && err_second.contains("Lua AI"),
            "{err_second}"
        );

        // Runtime fault in `ais[0]` is ALSO caught when legacy `ai` is present alongside `ais`.
        let err_alongside = sample(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Both","ai":"legacy.lua","ais":[{"name":"Sidekick","file":"bad.lua"}]}"#,
            ),
            ("legacy.lua", b"memory.ok = 1"),
            ("bad.lua", b"missing()"),
        ])
        .unwrap_err();
        assert!(
            err_alongside.contains("Sidekick") && err_alongside.contains("Lua AI"),
            "{err_alongside}"
        );
    }

    #[test]
    fn check_surfaces_logs_only_when_non_empty_and_accepts_unpacked_mod_dir() {
        // Silent mod omits `logs` from serialized JSON.
        let silent = sample(&[
            ("mod.json", br#"{"schema":1,"name":"Quiet","ai":"a.lua"}"#),
            ("a.lua", b"memory.n = (memory.n or 0) + 1"),
        ])
        .unwrap();
        assert!(silent[0].logs.is_empty());
        assert!(json!(silent[0]).get("logs").is_none());

        // Loud unpacked mod folder (`ModInput::Dir`) emits gameplay, AI, and mapgen logs.
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().join("loud_mod");
        std::fs::create_dir(&dir).unwrap();
        std::fs::write(
            dir.join("mod.json"),
            json!({
                "schema": 1,
                "name": "LoudDir",
                "ai": "ai.lua",
                "scripts": [{"file": "gp.lua", "events": ["start"]}],
                "generators": [{"name": "Bay", "file": "gen.lua"}]
            })
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            dir.join("ai.lua"),
            "if not memory.seen then memory.seen = true game.log('ai-ready') end",
        )
        .unwrap();
        std::fs::write(dir.join("gp.lua"), "game.log('gp-start')").unwrap();
        std::fs::write(
            dir.join("gen.lua"),
            "map.require_version(1) map.log('gen-ring') for _, p in ipairs(map.ring(55)) do map.start(p.x,p.y) end",
        )
        .unwrap();

        let selection = Selection::read_inputs(&[ModInput::Dir(dir)]).unwrap();
        let samples = selection
            .run(
                &mut client(),
                Options {
                    countries: Some(["West", "East"]),
                    ticks: 20,
                    ..Options::default()
                },
            )
            .unwrap();
        assert_eq!(samples.len(), 2);
        // Sample 0: installed map with gameplay + AI logs.
        let s0 = json!(samples[0]);
        let logs0: Vec<&str> = s0["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(logs0.iter().any(|l| l.contains("gp-start")), "{logs0:?}");
        assert!(logs0.iter().any(|l| l.contains("ai-ready")), "{logs0:?}");
        // Sample 1: generator preview includes mapgen log + gameplay + AI logs.
        let s1 = json!(samples[1]);
        let logs1: Vec<&str> = s1["logs"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert!(logs1.iter().any(|l| l.contains("gen-ring")), "{logs1:?}");
        assert!(logs1.iter().any(|l| l.contains("gp-start")), "{logs1:?}");
    }

    #[test]
    fn custom_koth_game_mode_mod_passes_mod_tool_check_cleanly() {
        let manifest = json!({
            "schema": 1,
            "name": "KOTH Mode",
            "scripts": [{
                "file": "koth.lua",
                "events": ["start", "victory"],
                "every": 5,
                "units": true,
                "buildings": true,
                "houses": true,
                "override_victory": true
            }]
        });
        let script = r#"
            if game.tick == 0 then
                memory.scores = { [0] = 0, [1] = 0 }
                local r = game.rand_int(1, 10)
                memory.seed_roll = r
                local u = game.units[1]
                unit.set_tag(u, "captain", true)
                house.add_credits(0, 500)
                game.notify("KOTH active")
                return
            end
            local caps = game.units_with_tag("captain", true)
            if #caps == 1 then
                memory.scores[0] = memory.scores[0] + 1
                if memory.scores[0] >= 3 then
                    game.declare_winner(0)
                end
            end
        "#;
        let report = sample(&[
            ("mod.json", manifest.to_string().as_bytes()),
            ("koth.lua", script.as_bytes()),
        ])
        .unwrap();
        assert_eq!(report.len(), 1);
        assert_eq!(report[0].scripts, 1);
        // start + 3 timer ticks (5, 10, 15) = 4 activations;
        // match ends early at tick 16 via declare_winner(0) well before 90 ticks.
        assert!(
            report[0].ticks < 90,
            "expected early KOTH finish: {:?}",
            report[0]
        );
        assert_eq!(report[0].script_activations, [4]);
    }
}
