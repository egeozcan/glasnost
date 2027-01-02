//! End-to-end client integration tests for the community mod catalog,
//! digest-verified remote archive downloads, consent screen metadata and
//! staging semantics, startup hydration / deep-link / invite sequencing,
//! read-only protection, modal routing, and mobile keyboard hooks.

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, Weak};

use bytes::Bytes;
use glasnost_fmt::pcm::Pcm;
use glasnost_ui::draw::{Prim, Rgba, colour};
use glasnost_ui::mods::{Action, Tab};
use serde_json::json;

use super::generation_tests::{files, finish};
use super::*;
use crate::art::tests::png;
use crate::game::link::{BrowserRole, Link};
use crate::game::mod_fetch::{FetchKind, FetchResponse};
use crate::game::mod_package::tests::{tiny, zip};
use crate::game::mod_store::{
    HydrateOutcome, Hydrated, MemoryModStore, ModStore, PersistedState, ZipLoad,
    collect_library_zips, sha256_hex,
};
use crate::game::mod_url::parse_startup_params;
use crate::settings::Store;

const CURATED_URL: &str = "https://catalog.example/mods/catalog.json";
const CUSTOM_URL: &str = "https://community.example/mods/catalog.json";

#[derive(Clone, Default)]
struct MemSettingsStore(Arc<Mutex<Option<String>>>);

impl MemSettingsStore {
    fn text(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }
}

impl Store for MemSettingsStore {
    fn read(&self) -> Option<String> {
        self.0.lock().unwrap().clone()
    }

    fn write(&self, text: &str) -> Result<(), String> {
        *self.0.lock().unwrap() = Some(text.to_owned());
        Ok(())
    }
}

#[derive(Clone)]
struct CountingModStore {
    inner: MemoryModStore,
    saves: Arc<AtomicUsize>,
}

impl CountingModStore {
    fn new(inner: MemoryModStore) -> Self {
        Self {
            inner,
            saves: Arc::new(AtomicUsize::new(0)),
        }
    }

    fn save_calls(&self) -> usize {
        self.saves.load(Ordering::SeqCst)
    }
}

impl ModStore for CountingModStore {
    fn load_state(&self) -> Result<Option<PersistedState>, String> {
        self.inner.load_state()
    }

    fn load_zip(&self, sha256: &str) -> ZipLoad {
        self.inner.load_zip(sha256)
    }

    fn save(&self, state: &PersistedState, zips: &[(String, Bytes)]) -> Result<(), String> {
        self.saves.fetch_add(1, Ordering::SeqCst);
        self.inner.save(state, zips)
    }
}

fn dummy_browser_connect(_role: BrowserRole, _ice: &Ice) -> Result<Box<dyn Link>, String> {
    Err("unused in integration test".into())
}

fn make_mod_zip(manifest: serde_json::Value, extra: &[(&str, &[u8])]) -> (Bytes, String) {
    let manifest_bytes = manifest.to_string().into_bytes();
    let mut members: Vec<(&str, &[u8])> = vec![("mod.json", &manifest_bytes)];
    members.extend_from_slice(extra);
    let data = Bytes::from(zip(&members));
    let digest = sha256_hex(&data);
    (data, digest)
}

fn money_zip(name: &str, credits: u32, extra_fields: Option<serde_json::Value>) -> (Bytes, String) {
    let mut manifest = json!({
        "schema": 1,
        "name": name,
        "rules": ["setup.jsonc"],
    });
    if let Some(serde_json::Value::Object(map)) = extra_fields {
        for (k, v) in map {
            manifest[k] = v;
        }
    }
    let rule = json!({"schema":1,"mode":"patch","sim":{"general":{"economy":{
        "min_money":2000, "max_money":26000, "money":credits, "money_increment":500, "crates":false
    }}}});
    let rule_bytes = rule.to_string().into_bytes();
    make_mod_zip(manifest, &[("setup.jsonc", &rule_bytes)])
}

fn bad_rule_zip(name: &str) -> (Bytes, String) {
    let manifest = json!({
        "schema": 1,
        "name": name,
        "rules": ["setup.jsonc"],
    });
    let bad = br#"{"schema":1,"mode":"patch","sim":{"weapons":{"Unknown":{"damage":77}}}}"#;
    make_mod_zip(manifest, &[("setup.jsonc", bad)])
}

fn full_capabilities_zip(name: &str) -> (Bytes, String) {
    let manifest = json!({
        "schema": 1,
        "name": name,
        "rules": ["setup.jsonc"],
        "art": "glasnost-art/pack.json",
        "audio": "audio/audio.json",
        "strings": "strings.json",
        "effects": [{
            "on": "destroyed",
            "target": "MESKIFF",
            "file": "boom.png",
            "columns": 2,
            "rows": 1
        }],
        "maps": [{"name": "Quartz", "file": "quartz.map"}],
        "scripts": [{"file": "ability.lua", "events": ["start"]}],
        "ais": [{"name": "Tactician", "file": "bot.lua"}],
        "generators": [{"name": "Shore", "file": "shore.lua"}],
        "requires": ["core-pack"],
        "conflicts": ["old-pack"],
        "load_after": ["base-pack"],
    });
    let rule = json!({"schema":1,"mode":"patch","sim":{"general":{"economy":{
        "min_money":2000, "max_money":26000, "money":14000, "money_increment":500, "crates":false
    }}}})
    .to_string()
    .into_bytes();
    let art_pack = json!({
        "version": 1,
        "entries": [{"model": "Hull", "file": "hull.obj"}]
    })
    .to_string()
    .into_bytes();
    let hull_obj = b"v -0.1 0 0\nv 0.1 0 0\nv 0 0.1 1\nf 1 2 3\n";
    let wav = Pcm::synthetic_tone(11025, 1, 256, 40, 6000, 7).to_wav();
    let audio_json = json!({
        "schema": 1,
        "sounds": {"Ping": {"files": ["audio/ping.wav"]}}
    })
    .to_string()
    .into_bytes();
    let strings_json = json!({
        "schema": 1,
        "labels": {"NAME:E1": "Rifle Trooper"}
    })
    .to_string()
    .into_bytes();
    let boom_png = png(8, 4, [255, 80, 10, 255]);
    let map_text = tiny().text().into_bytes();
    make_mod_zip(
        manifest,
        &[
            ("setup.jsonc", &rule),
            ("glasnost-art/pack.json", &art_pack),
            ("glasnost-art/hull.obj", hull_obj),
            ("audio/audio.json", &audio_json),
            ("audio/ping.wav", &wav),
            ("strings.json", &strings_json),
            ("boom.png", &boom_png),
            ("quartz.map", &map_text),
            ("ability.lua", b"game.notify('ok')"),
            ("bot.lua", b"return"),
            ("shore.lua", b"map.require_version(1)"),
        ],
    )
}

fn fetcher_from_map(routes: BTreeMap<String, Result<Bytes, FetchError>>) -> RemoteFetcher {
    let routes = Arc::new(routes);
    RemoteFetcher(Arc::new(
        move |url: ValidatedUrl, _kind: FetchKind, lifetime: Weak<()>| {
            if lifetime.upgrade().is_none() {
                return Err(FetchError::Cancelled);
            }
            match routes.get(url.as_str()) {
                Some(Ok(bytes)) => Ok(FetchResponse {
                    bytes: bytes.clone(),
                    url,
                }),
                Some(Err(err)) => Err(err.clone()),
                None => Err(FetchError::HttpStatus(404)),
            }
        },
    ))
}

fn seeded_store(packages: &[(&Bytes, bool)]) -> MemoryModStore {
    let store = MemoryModStore::new();
    let mut lib = ModLibrary::default();
    for (bytes, enabled) in packages {
        let pkg = Arc::new(ModPackage::parse(bytes).unwrap());
        lib.add(pkg).unwrap();
        lib.entries.last_mut().unwrap().enabled = *enabled;
    }
    let state = PersistedState::from_library(&lib);
    let zips = collect_library_zips(&lib);
    store.save(&state, &zips).unwrap();
    store
}

fn base_with_fetcher(fetcher: RemoteFetcher) -> Client {
    let mut c = Client::new();
    c.resize((960, 720));
    c.set_default_catalog_url(CURATED_URL.into());
    c.set_remote_fetcher(fetcher);
    c.mount(files());
    finish(&mut c);
    assert!(c.idle_menu() && c.offer_mod(), "{}", c.status);
    c
}

fn open_manager(c: &mut Client) {
    let _ = c.frame();
    let r = c.menu_targets.rect_of(&MenuHit::Mod).unwrap();
    access_tests::click(c, r);
}

fn click(c: &mut Client, action: Action) {
    let _ = c.frame();
    let r = c
        .menu_targets
        .rect_of(&MenuHit::Manage(action))
        .unwrap_or_else(|| panic!("{action:?} unavailable (probe={})", c.mods_probe()));
    access_tests::click(c, r);
}

fn download_catalog_item(c: &mut Client, idx: usize) {
    c.catalog.reveal = Some(Action::CatalogDownload(idx));
    click(c, Action::CatalogDownload(idx));
}

fn complete(c: &mut Client, job: Job) {
    c.done(pollster::block_on(Box::pin(run_job(job))));
}

fn credits(c: &mut Client) -> i32 {
    c.menu_press(MenuHit::Skirmish);
    let result = c.shell.setup.as_ref().unwrap().credits;
    c.setup_press(SetupHit::Back);
    result
}

fn start_match(c: &mut Client) {
    c.menu_press(MenuHit::Skirmish);
    c.next_seed = 193;
    c.setup_press(SetupHit::Start_);
    while let Some(job) = c.job.take() {
        complete(c, job);
    }
    assert_eq!(c.shell.screen, Screen::Game, "{}", c.status);
}

fn collect_coloured_text<'a>(draw: &'a DrawList, expected: Rgba, out: &mut Vec<&'a str>) {
    for p in &draw.prims {
        match p {
            Prim::Text { text, rgba, .. } | Prim::TextMed { text, rgba, .. }
                if *rgba == expected =>
            {
                out.push(text.as_str());
            }
            Prim::Clip { list, .. } | Prim::Layer { list, .. } => {
                collect_coloured_text(list, expected, out);
            }
            _ => {}
        }
    }
}

fn has_coloured_text(draw: &DrawList, needle: &str, expected: Rgba) -> bool {
    let mut parts = Vec::new();
    collect_coloured_text(draw, expected, &mut parts);
    let joined = parts.join(" ");
    let concat = parts.concat();
    joined.contains(needle) || concat.contains(needle)
}

fn flattened_text(draw: &DrawList) -> String {
    draw.texts().concat()
}

#[test]
fn remote_cosmetics_disclose_capabilities_and_lua_maps_block_gameplay_even_disabled() {
    let (visuals, digest) = make_mod_zip(
        json!({"schema":1,"name":"Dusk","client_only":true,
               "art":"glasnost-art/pack.json","vfx":"vfx.json","tilesets":"tilesets.json"}),
        &[
            ("glasnost-art/pack.json", br#"{"version":1,"entries":[{"model":"CART","file":"cart.glb","animations":{"move":"move"}}]}"#),
            ("glasnost-art/cart.glb", &crate::art::tests::synthetic_skinned_glb()),
            ("vfx.json", br#"{"schema":1,"beams":{"ray":{"duration_ms":150,"color":[255,100,0,255]}}}"#),
            ("tilesets.json", br#"{"schema":1,"biomes":[{"id":"dusk","name":"Dusk"}]}"#),
        ],
    );
    let (gameplay, game_digest) = money_zip("Rules", 12000, None);
    let art_url = "https://catalog.example/mods/dusk.zip";
    let game_url = "https://catalog.example/mods/rules.zip";
    let mut c = base_with_fetcher(fetcher_from_map(BTreeMap::from([
        (art_url.into(), Ok(visuals)),
        (game_url.into(), Ok(gameplay)),
    ])));
    c.resize((1100, 1200));
    let download = |c: &mut Client, url: &str, expected_sha256: String| {
        c.start_remote_mod_download(RemoteModRequest {
            url: ValidatedUrl::parse(url).unwrap(),
            expected_sha256,
            expected_bytes: None,
            catalog_meta: None,
            label: None,
        });
        finish(c);
        assert_eq!(c.mods_probe(), "review:ready");
    };
    download(&mut c, art_url, digest);
    let text = flattened_text(&c.frame().0);
    for label in ["Animated models", "VFX", "Tilesets", "Client only"] {
        assert!(text.contains(label), "{text}");
    }
    assert!(c.library.entries.is_empty());
    click(&mut c, Action::ReviewInstall);
    finish(&mut c);
    assert!(c.active_mod().unwrap().compose_shared().unwrap().is_none());
    assert_eq!(c.library.entries.len(), 1);
    c.lua_map = Some(Ok("map.ring()".into()));
    open_manager(&mut c);
    for pending in [false, true] {
        if pending {
            click(&mut c, Action::Toggle(0));
        }
        assert_eq!(c.has_pending_selection(), pending);
        download(&mut c, game_url, game_digest.clone());
        let text = flattened_text(&c.frame().0);
        assert!(text.contains("client-only cosmetic"), "{text}");
        for action in [Action::ReviewInstall, Action::ReviewAddDisabled] {
            let hit = MenuHit::Manage(action);
            assert!(c.menu_targets.rect_of(&hit).is_none());
            c.menu_press(hit);
            assert_eq!(c.mods_probe(), "review:ready");
            assert!(c.library.all_local_cosmetic_only());
            assert!(c.editor.as_ref().unwrap().draft.all_local_cosmetic_only());
        }
        click(&mut c, Action::ReviewClose);
    }
}

#[test]
fn catalog_browsing_search_compatibility_and_custom_feed_persistence_survives_reset() {
    let (free_zip, free_sha) = money_zip("Field Command", 12500, None);
    let (yr_zip, yr_sha) = money_zip("Tactical Patch", 14500, Some(json!({"target_game": "yr"})));
    let (any_zip, any_sha) = money_zip("Sky Maps", 13000, None);
    let (comm_zip, comm_sha) = money_zip("Community Pack", 15500, None);

    let curated_json = json!({
        "schema": 1,
        "name": "Official Mods",
        "mods": [
            {
                "id": "field-command",
                "name": "Field Command",
                "author": "Glasnost Project",
                "version": "1.0.0",
                "summary": "Earn XP upgrades during skirmish matches.",
                "tags": ["rules", "upgrades"],
                "target_game": "free",
                "url": "Field-Command.zip",
                "bytes": free_zip.len(),
                "sha256": free_sha,
            },
            {
                "id": "tactical-patch",
                "name": "Tactical Patch",
                "author": "YR Team",
                "version": "1.2.0",
                "summary": "Balance tweaks for Yuri's Revenge.",
                "tags": ["rules", "balance"],
                "target_game": "yr",
                "url": "Tactical-Patch.zip",
                "bytes": yr_zip.len(),
                "sha256": yr_sha,
            },
            {
                "id": "sky-maps",
                "name": "Sky Maps",
                "author": "Cartographer",
                "version": "2.0.0",
                "summary": "Highland skirmish pack.",
                "tags": ["maps"],
                "target_game": "any",
                "url": "Sky-Maps.zip",
                "bytes": any_zip.len(),
                "sha256": any_sha,
            }
        ]
    });
    let custom_json = json!({
        "schema": 1,
        "name": "Community Feed",
        "mods": [{
            "id": "community-pack",
            "name": "Community Pack",
            "author": "Community",
            "version": "0.9.0",
            "summary": "Custom feed rules mod.",
            "tags": ["community"],
            "target_game": "any",
            "url": "Community-Pack.zip",
            "bytes": comm_zip.len(),
            "sha256": comm_sha,
        }]
    });

    let mut routes = BTreeMap::new();
    routes.insert(
        CURATED_URL.into(),
        Ok(Bytes::from(curated_json.to_string())),
    );
    routes.insert(CUSTOM_URL.into(), Ok(Bytes::from(custom_json.to_string())));
    routes.insert(
        "https://catalog.example/mods/Field-Command.zip".into(),
        Ok(free_zip),
    );
    routes.insert(
        "https://catalog.example/mods/Tactical-Patch.zip".into(),
        Ok(yr_zip),
    );
    routes.insert(
        "https://catalog.example/mods/Sky-Maps.zip".into(),
        Ok(any_zip),
    );
    routes.insert(
        "https://community.example/mods/Community-Pack.zip".into(),
        Ok(comm_zip),
    );

    let settings_store = MemSettingsStore::default();
    let mut c = Client::new();
    c.resize((960, 720));
    c.attach_store(Box::new(settings_store.clone()));
    c.set_default_catalog_url(CURATED_URL.into());
    c.set_remote_fetcher(fetcher_from_map(routes));
    c.mount(files());
    finish(&mut c);

    // Open Mods -> Catalog tab fetches feed.
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    assert_eq!(c.mods_probe(), "catalog:loading");
    finish(&mut c);
    assert_eq!(c.mods_probe(), "catalog:ready");
    assert_eq!(c.filtered_catalog_indices().len(), 3);

    // Multi-token search filtering.
    click(&mut c, Action::CatalogSearchField);
    c.typed("rules upgrades");
    assert_eq!(c.filtered_catalog_indices(), vec![0]);
    let text = flattened_text(&c.frame().0);
    assert!(
        text.contains("Field Command") && !text.contains("Tactical Patch"),
        "{text}"
    );

    click(&mut c, Action::CatalogClearSearch);
    assert_eq!(c.filtered_catalog_indices().len(), 3);

    // Pack compatibility toggle (synthetic install is Yuri's Revenge).
    click(&mut c, Action::CatalogCompatibleOnly);
    assert_eq!(c.filtered_catalog_indices(), vec![1, 2]);
    let text = flattened_text(&c.frame().0);
    assert!(
        !text.contains("Field Command") && text.contains("Tactical Patch"),
        "{text}"
    );
    click(&mut c, Action::CatalogCompatibleOnly);
    assert_eq!(c.filtered_catalog_indices().len(), 3);

    // Add custom feed -> persists in Settings Store and loads custom catalog.
    click(&mut c, Action::CatalogToggleAddFeed);
    c.typed(CUSTOM_URL);
    click(&mut c, Action::CatalogAddFeed);
    finish(&mut c);
    assert_eq!(c.mods_probe(), "catalog:ready");
    assert_eq!(c.settings.catalog_feeds, vec![CUSTOM_URL.to_owned()]);
    assert_eq!(c.settings.catalog_active, CUSTOM_URL);
    let saved_settings = settings_store.text().unwrap();
    assert!(
        saved_settings.contains(&format!("catalog.feed={CUSTOM_URL}")),
        "{saved_settings}"
    );
    assert!(
        saved_settings.contains(&format!("catalog.active={CUSTOM_URL}")),
        "{saved_settings}"
    );
    let text = flattened_text(&c.frame().0);
    assert!(text.contains("Community Pack"), "{text}");

    // Switch back to curated feed and back to custom feed.
    click(&mut c, Action::CatalogNextFeed);
    finish(&mut c);
    assert!(c.settings.catalog_active.is_empty());
    assert!(c.frame().0.texts().join(" ").contains("Field Command"));

    click(&mut c, Action::CatalogNextFeed);
    finish(&mut c);
    assert_eq!(c.settings.catalog_active, CUSTOM_URL);
    assert!(c.frame().0.texts().join(" ").contains("Community Pack"));

    // Custom feeds and active selection survive SettingsHit::Reset!
    click(&mut c, Action::Cancel);
    assert!(c.idle_menu());
    c.menu_press(MenuHit::Settings);
    assert_eq!(c.shell.screen, Screen::Settings);
    c.settings_click(SettingsHit::Reset);
    c.settings_click(SettingsHit::Back);
    assert_eq!(c.shell.screen, Screen::Menu);
    assert_eq!(c.settings.catalog_feeds, vec![CUSTOM_URL.to_owned()]);
    assert_eq!(c.settings.catalog_active, CUSTOM_URL);

    // Remove custom feed -> returns to curated feed and persists removal.
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    finish(&mut c);
    click(&mut c, Action::CatalogRemoveFeed);
    finish(&mut c);
    assert!(c.settings.catalog_feeds.is_empty());
    assert!(c.settings.catalog_active.is_empty());
    assert!(!settings_store.text().unwrap().contains("catalog.feed="));
}

#[test]
fn catalog_download_sha256_verification_consent_metadata_discrepancy_and_decline() {
    let (cap_zip, cap_sha) = full_capabilities_zip("Full Showcase");
    let (contradict_zip, contradict_sha) = money_zip(
        "Verified Name",
        14200,
        Some(json!({
            "author": "Real Author",
            "version": "3.0.0",
            "description": "Manifest description.",
            "target_game": "yr",
        })),
    );

    let catalog_json = json!({
        "schema": 1,
        "name": "Showcase Feed",
        "mods": [
            {
                "id": "full-showcase",
                "name": "Full Showcase",
                "author": "Catalog Author",
                "version": "2.1.0",
                "summary": "Catalog fallback summary.",
                "tags": ["showcase"],
                "target_game": "any",
                "url": "Full-Showcase.zip",
                "bytes": cap_zip.len(),
                "sha256": cap_sha,
            },
            {
                "id": "contradict-mod",
                "name": "Catalog Alias",
                "author": "Other Author",
                "version": "0.1.0",
                "summary": "Catalog claims Free Pack.",
                "tags": ["rules"],
                "target_game": "free",
                "url": "Contradict.zip",
                "bytes": contradict_zip.len(),
                "sha256": contradict_sha,
            }
        ]
    });

    let mut routes = BTreeMap::new();
    routes.insert(
        CURATED_URL.into(),
        Ok(Bytes::from(catalog_json.to_string())),
    );
    routes.insert(
        "https://catalog.example/mods/Full-Showcase.zip".into(),
        Ok(cap_zip),
    );
    routes.insert(
        "https://catalog.example/mods/Contradict.zip".into(),
        Ok(contradict_zip),
    );

    let store = MemoryModStore::new();
    let mut c = Client::new();
    c.resize((960, 1400));
    c.attach_mod_store(Box::new(store.clone()));
    c.set_default_catalog_url(CURATED_URL.into());
    c.set_remote_fetcher(fetcher_from_map(routes));
    c.mount(files());
    finish(&mut c);

    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    finish(&mut c);

    // 1. Download full-capabilities mod (manifest omits version/author/description -> (catalog) fallback).
    click(&mut c, Action::CatalogDownload(0));
    assert_eq!(c.mods_probe(), "review:downloading");
    finish(&mut c);
    assert_eq!(c.mods_probe(), "review:ready");
    assert!(c.active_mod().is_none(), "never auto-enable remote mod");

    let (draw, _) = c.frame();
    let text = flattened_text(&draw);
    for expected in [
        "Full Showcase",
        "v2.1.0 (catalog)",
        "Author: Catalog Author (catalog)",
        "Catalog fallback summary. (catalog)",
        "Origin: https://catalog.example/mods/Full-Showcase.zip",
        "SHA-256: VERIFIED",
        cap_sha.as_str(),
        "Rules",
        "Art",
        "Audio",
        "Strings",
        "Effects (1)",
        "Maps (1)",
        "Gameplay Lua (1)",
        "Gameplay Lua affects all sides.",
        "Lua AI (1)",
        "Map generators (1)",
        "Requires: core-pack",
        "Conflicts: old-pack",
        "Load after: base-pack",
    ] {
        assert!(text.contains(expected), "missing {expected:?} in: {text}");
    }

    // Decline leaves library and MemoryModStore completely untouched.
    click(&mut c, Action::ReviewClose);
    assert!(c.remote_review.is_none());
    assert!(c.library.entries.is_empty());
    assert!(store.state().is_none());

    // 2. Manifest contradicting catalog displays verified manifest + ACCENT discrepancy warning.
    click(&mut c, Action::CatalogDownload(1));
    finish(&mut c);
    assert_eq!(c.mods_probe(), "review:ready");
    let (draw, _) = c.frame();
    let text = draw.texts().join(" ");
    assert!(text.contains("Verified Name"), "{text}");
    assert!(text.contains("Author: Real Author"), "{text}");
    assert!(text.contains("Target: Yuri's Revenge"), "{text}");
    assert!(
        has_coloured_text(
            &draw,
            "Catalog metadata differs from verified mod.json (verified manifest takes precedence).",
            colour::ACCENT,
        ),
        "expected ACCENT discrepancy notice in: {text}"
    );
    // Verified manifest targets YR (compatible), so Install and apply IS enabled.
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewInstall))
            .is_some()
    );
    click(&mut c, Action::ReviewClose);
    assert!(c.library.entries.is_empty());
    assert!(store.state().is_none());
}

#[test]
fn transactional_install_clean_dirty_draft_failed_apply_and_mounted_overwrite_guard() {
    let (mod_a, sha_a) = money_zip("AlphaMod", 12500, None);
    let (mod_b, sha_b) = money_zip("BetaMod", 13500, None);
    let (mod_c, sha_c) = money_zip("GammaMod", 14500, None);
    let (mod_d, sha_d) = money_zip("DeltaMod", 15500, None);
    let (mod_e, sha_e) = money_zip("EpsilonMod", 16500, None);
    let (mod_bad, sha_bad) = bad_rule_zip("BrokenRemote");
    let (mod_dep, sha_dep) = money_zip(
        "NeedsCore",
        17000,
        Some(json!({"requires": ["missing-core"]})),
    );
    let (mod_e_v2, sha_e_v2) = money_zip("EpsilonMod", 18500, None);

    let catalog_json = json!({
        "schema": 1,
        "name": "Transactional Feed",
        "mods": [
            {"id":"beta","name":"BetaMod","author":"T","version":"1.0","summary":"B","target_game":"any","url":"b.zip","bytes":mod_b.len(),"sha256":sha_b},
            {"id":"gamma","name":"GammaMod","author":"T","version":"1.0","summary":"G","target_game":"any","url":"c.zip","bytes":mod_c.len(),"sha256":sha_c},
            {"id":"delta","name":"DeltaMod","author":"T","version":"1.0","summary":"D","target_game":"any","url":"d.zip","bytes":mod_d.len(),"sha256":sha_d},
            {"id":"epsilon","name":"EpsilonMod","author":"T","version":"1.0","summary":"E","target_game":"any","url":"e.zip","bytes":mod_e.len(),"sha256":sha_e},
            {"id":"broken","name":"BrokenRemote","author":"T","version":"1.0","summary":"X","target_game":"any","url":"bad.zip","bytes":mod_bad.len(),"sha256":sha_bad},
            {"id":"needs-core","name":"NeedsCore","author":"T","version":"1.0","summary":"Dep","target_game":"any","url":"dep.zip","bytes":mod_dep.len(),"sha256":sha_dep},
            {"id":"epsilon-v2","name":"EpsilonMod","author":"T","version":"2.0","summary":"E2","target_game":"any","url":"e2.zip","bytes":mod_e_v2.len(),"sha256":sha_e_v2}
        ]
    });

    let mut routes = BTreeMap::new();
    routes.insert(
        CURATED_URL.into(),
        Ok(Bytes::from(catalog_json.to_string())),
    );
    routes.insert("https://catalog.example/mods/a.zip".into(), Ok(mod_a));
    routes.insert("https://catalog.example/mods/b.zip".into(), Ok(mod_b));
    routes.insert("https://catalog.example/mods/c.zip".into(), Ok(mod_c));
    routes.insert("https://catalog.example/mods/d.zip".into(), Ok(mod_d));
    routes.insert("https://catalog.example/mods/e.zip".into(), Ok(mod_e));
    routes.insert("https://catalog.example/mods/bad.zip".into(), Ok(mod_bad));
    routes.insert("https://catalog.example/mods/dep.zip".into(), Ok(mod_dep));
    routes.insert("https://catalog.example/mods/e2.zip".into(), Ok(mod_e_v2));

    let store = MemoryModStore::new();
    let mut c = Client::new();
    c.resize((960, 900));
    c.attach_mod_store(Box::new(store.clone()));
    c.set_default_catalog_url(CURATED_URL.into());
    c.set_remote_fetcher(fetcher_from_map(routes.clone()));
    let link_a = ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/a.zip").unwrap(),
        sha256: sha_a,
    };
    c.set_startup_mod_link(Some(Ok(link_a)));
    c.mount(files());
    finish(&mut c);

    // 1. Clean standalone Add disabled persists immediately without activating.
    assert_eq!(c.mods_probe(), "review:ready");
    click(&mut c, Action::ReviewAddDisabled);
    assert!(c.idle_menu());
    assert!(c.active_mod().is_none());
    assert_eq!(c.library.entries.len(), 1);
    assert!(!c.library.entries[0].enabled);
    assert_eq!(store.state().unwrap().entries.len(), 1);

    // 2. Clean Mod Manager draft Add disabled persists immediately without activating.
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    finish(&mut c);
    download_catalog_item(&mut c, 0); // BetaMod
    finish(&mut c);
    assert_eq!(c.mods_probe(), "review:ready");
    click(&mut c, Action::ReviewAddDisabled);
    assert!(c.active_mod().is_none());
    assert_eq!(c.library.entries.len(), 2);
    assert_eq!(store.state().unwrap().entries.len(), 2);

    // 3. Dirty Mod Manager draft stages BOTH enabled and disabled into draft ONLY.
    click(&mut c, Action::Tab(Tab::Installed));
    click(&mut c, Action::Toggle(0)); // Dirty!
    assert!(c.has_pending_selection());
    click(&mut c, Action::Tab(Tab::Catalog));
    download_catalog_item(&mut c, 1); // GammaMod
    finish(&mut c);
    let text = flattened_text(&c.frame().0);
    assert!(
        text.contains(
            "You have unapplied mod changes. Accepting stages this mod in Mods for explicit Apply."
        ),
        "{text}"
    );
    assert!(text.contains("Stage enabled in draft"), "{text}");
    assert!(text.contains("Stage disabled in draft"), "{text}");
    click(&mut c, Action::ReviewAddDisabled);
    assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Installed);
    assert_eq!(c.editor.as_ref().unwrap().draft.entries.len(), 3);
    assert!(!c.editor.as_ref().unwrap().draft.entries[2].enabled);
    assert_eq!(c.library.entries.len(), 2);
    assert_eq!(store.state().unwrap().entries.len(), 2);

    // Stage enabled in dirty draft -> also draft ONLY.
    click(&mut c, Action::Tab(Tab::Catalog));
    download_catalog_item(&mut c, 2); // DeltaMod
    finish(&mut c);
    click(&mut c, Action::ReviewInstall);
    assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Installed);
    assert_eq!(c.editor.as_ref().unwrap().draft.entries.len(), 4);
    assert!(c.editor.as_ref().unwrap().draft.entries[3].enabled);
    assert_eq!(c.library.entries.len(), 2);
    assert_eq!(store.state().unwrap().entries.len(), 2);

    // Cancelling dirty draft restores clean state.
    click(&mut c, Action::Cancel);
    assert!(c.idle_menu());
    assert_eq!(c.library.entries.len(), 2);
    assert_eq!(store.state().unwrap().entries.len(), 2);

    // 4. Clean Install and apply persists ONLY on Done::Mod { menu: Ok(_) }.
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    download_catalog_item(&mut c, 3); // EpsilonMod
    finish(&mut c);
    click(&mut c, Action::ReviewInstall);
    assert!(c.busy(), "should start Job::Mod");
    assert_eq!(
        store.state().unwrap().entries.len(),
        2,
        "must not persist before Done::Mod succeeds"
    );
    finish(&mut c);
    assert!(c.idle_menu());
    assert_eq!(credits(&mut c), 16500);
    assert_eq!(c.library.entries.len(), 3);
    assert_eq!(store.state().unwrap().entries.len(), 3);

    // 5. Failed Done::Mod opens Installed tab with editable draft & diagnostic; library & store untouched.
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    download_catalog_item(&mut c, 4); // BrokenRemote
    finish(&mut c);
    click(&mut c, Action::ReviewInstall);
    finish(&mut c);
    assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Installed);
    assert!(
        c.editor
            .as_ref()
            .unwrap()
            .error
            .as_deref()
            .is_some_and(|e| e.contains("Unknown"))
    );
    assert_eq!(c.library.entries.len(), 3);
    assert_eq!(store.state().unwrap().entries.len(), 3);
    click(&mut c, Action::Cancel);

    // 6. Unmet `requires` dependency opens Installed tab with diagnostic; library & store untouched.
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    download_catalog_item(&mut c, 5); // NeedsCore
    finish(&mut c);
    click(&mut c, Action::ReviewInstall);
    assert!(c.job.is_none());
    assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Installed);
    assert!(c.editor.as_ref().unwrap().preview.is_err());
    assert_eq!(c.library.entries.len(), 3);
    assert_eq!(store.state().unwrap().entries.len(), 3);
    click(&mut c, Action::Cancel);

    // 7. Mounted-mod overwrite guard: replacing currently enabled EpsilonMod disables Add disabled.
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    download_catalog_item(&mut c, 6); // EpsilonMod v2
    finish(&mut c);
    let text = flattened_text(&c.frame().0);
    assert!(
        text.contains(
            "Replaces currently enabled 'EpsilonMod'. Use Install and apply, or disable it in Mods first."
        ),
        "{text}"
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewAddDisabled))
            .is_none()
    );
    // Attempting direct press must be ignored.
    c.menu_press(MenuHit::Manage(Action::ReviewAddDisabled));
    assert!(c.remote_review.is_some());
    click(&mut c, Action::ReviewClose);
    click(&mut c, Action::Cancel);

    // Restart preserves the valid enabled EpsilonMod (16500) untouched.
    let mut c2 = Client::new();
    c2.resize((960, 720));
    c2.attach_mod_store(Box::new(store));
    c2.mount(files());
    finish(&mut c2);
    assert_eq!(c2.active_mod().unwrap().name(), "EpsilonMod");
    assert_eq!(credits(&mut c2), 16500);
}

#[test]
fn failed_startup_restoration_stages_remote_mod_into_draft() {
    let (bad_zip, _) = bad_rule_zip("SavedBroken");
    let store = seeded_store(&[(&bad_zip, true)]);

    let (good_zip, good_sha) = money_zip("FreshRemote", 14500, None);
    let mut routes = BTreeMap::new();
    routes.insert(
        "https://catalog.example/mods/fresh.zip".into(),
        Ok(good_zip),
    );

    let mut c = Client::new();
    c.resize((960, 900));
    c.attach_mod_store(Box::new(store.clone()));
    c.set_remote_fetcher(fetcher_from_map(routes));
    c.set_startup_mod_link(Some(Ok(ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/fresh.zip").unwrap(),
        sha256: good_sha,
    })));
    c.mount(files());
    finish(&mut c);

    // Failed startup restoration left unapplied enabled entry in library -> has_pending_selection().
    assert!(c.active_mod().is_none());
    assert_eq!(c.library.entries.len(), 1);
    assert!(c.has_pending_selection());
    assert_eq!(c.mods_probe(), "review:ready");

    let text = flattened_text(&c.frame().0);
    assert!(
        text.contains(
            "You have unapplied mod changes. Accepting stages this mod in Mods for explicit Apply."
        ),
        "{text}"
    );
    assert!(text.contains("Stage enabled in draft"), "{text}");
    assert!(text.contains("Stage disabled in draft"), "{text}");

    // Accepting stages into Mods draft ONLY without touching store or applying.
    click(&mut c, Action::ReviewInstall);
    assert!(c.job.is_none());
    assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Installed);
    assert_eq!(c.editor.as_ref().unwrap().draft.entries.len(), 2);
    assert_eq!(c.library.entries.len(), 1);
    assert_eq!(store.state().unwrap().entries.len(), 1);
}

#[test]
fn advisory_catalog_target_vs_authoritative_manifest_target() {
    // 1. Shipped-style Free Pack catalog entry: mod.json omits target_game (Any), catalog declares "free".
    let (advisory_zip, advisory_sha) = money_zip("Opening Funds", 13500, None);
    // 2. Explicit non-Any manifest target_game: "free" on YR install.
    let (strict_zip, strict_sha) = money_zip(
        "Free Exclusive",
        14500,
        Some(json!({"target_game": "free"})),
    );

    let catalog_json = json!({
        "schema": 1,
        "name": "Target Check Feed",
        "mods": [
            {
                "id": "opening-funds",
                "name": "Opening Funds",
                "author": "Glasnost Project",
                "version": "1.0.0",
                "summary": "Starts with 13,500 credits.",
                "tags": ["rules"],
                "target_game": "free",
                "url": "Opening-Funds.zip",
                "bytes": advisory_zip.len(),
                "sha256": advisory_sha,
            },
            {
                "id": "free-exclusive",
                "name": "Free Exclusive",
                "author": "Glasnost Project",
                "version": "1.0.0",
                "summary": "Strictly for Free Pack.",
                "tags": ["rules"],
                "target_game": "free",
                "url": "Free-Exclusive.zip",
                "bytes": strict_zip.len(),
                "sha256": strict_sha,
            }
        ]
    });

    let mut routes = BTreeMap::new();
    routes.insert(
        CURATED_URL.into(),
        Ok(Bytes::from(catalog_json.to_string())),
    );
    routes.insert(
        "https://catalog.example/mods/Opening-Funds.zip".into(),
        Ok(advisory_zip),
    );
    routes.insert(
        "https://catalog.example/mods/Free-Exclusive.zip".into(),
        Ok(strict_zip),
    );

    let store = MemoryModStore::new();
    let mut c = Client::new();
    c.resize((960, 900));
    c.attach_mod_store(Box::new(store.clone()));
    c.set_default_catalog_url(CURATED_URL.into());
    c.set_remote_fetcher(fetcher_from_map(routes));
    c.mount(files());
    finish(&mut c);

    // Pre-download Catalog card shows ONLY "Catalog targets Free Pack" (never "manifest allows any").
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    finish(&mut c);
    let (draw, _) = c.frame();
    let text = draw.texts().join(" ");
    assert!(
        has_coloured_text(&draw, "Catalog targets Free Pack", colour::ACCENT),
        "{text}"
    );
    assert!(!text.contains("manifest allows any"), "{text}");

    // Download advisory entry -> Consent Screen shows "(catalog; manifest allows any)" and allows install.
    click(&mut c, Action::CatalogDownload(0));
    finish(&mut c);
    let (draw, _) = c.frame();
    let text = draw.texts().join(" ");
    assert!(
        has_coloured_text(
            &draw,
            "Target: Free Pack (catalog; manifest allows any)",
            colour::ACCENT,
        ),
        "{text}"
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewInstall))
            .is_some()
    );

    // Add disabled -> Toggle -> Apply -> restart stays completely consistent.
    click(&mut c, Action::ReviewAddDisabled);
    click(&mut c, Action::Tab(Tab::Installed));
    click(&mut c, Action::Toggle(0));
    click(&mut c, Action::Apply);
    finish(&mut c);
    assert_eq!(credits(&mut c), 13500);

    let mut c_restart = Client::new();
    c_restart.resize((960, 720));
    c_restart.attach_mod_store(Box::new(store.clone()));
    c_restart.mount(files());
    finish(&mut c_restart);
    assert_eq!(c_restart.active_mod().unwrap().name(), "Opening Funds");
    assert_eq!(credits(&mut c_restart), 13500);

    // Explicit non-Any manifest mismatch blocks Install and apply while permitting Add disabled / Decline.
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    click(&mut c, Action::CatalogDownload(1));
    finish(&mut c);
    let text = flattened_text(&c.frame().0);
    assert!(
        text.contains("Free Exclusive targets Free Pack, not Yuri's Revenge."),
        "{text}"
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewInstall))
            .is_none()
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewAddDisabled))
            .is_some()
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewClose))
            .is_some()
    );
    click(&mut c, Action::ReviewAddDisabled);
    assert_eq!(c.library.entries.len(), 2);
    assert!(!c.library.entries[1].enabled);
}

#[test]
fn startup_hydration_deep_links_retry_and_combined_invite_sequencing() {
    let (ok_zip, ok_sha) = money_zip("LinkMod", 14000, None);
    let (bad_zip, bad_sha) = bad_rule_zip("BrokenLinkMod");
    let catalog_json = json!({
        "schema": 1,
        "name": "Deep Link Catalog",
        "mods": [{
            "id": "link-mod",
            "name": "LinkMod",
            "author": "Test",
            "version": "1.0.0",
            "summary": "From catalog.",
            "target_game": "any",
            "url": "link.zip",
            "bytes": ok_zip.len(),
            "sha256": ok_sha,
        }]
    });

    // 1. Standalone ?mod=&sha256= without attached store does not deadlock and recovers on Retry.
    let attempts = Arc::new(AtomicUsize::new(0));
    let attempts_clone = attempts.clone();
    let ok_zip_clone = ok_zip.clone();
    let flaky_fetcher = RemoteFetcher(Arc::new(move |url, _kind, _life| {
        if attempts_clone.fetch_add(1, Ordering::SeqCst) == 0 {
            return Err(FetchError::CorsOrNetwork("temporary outage".into()));
        }
        Ok(FetchResponse {
            bytes: ok_zip_clone.clone(),
            url,
        })
    }));
    let mut c_retry = Client::new();
    c_retry.resize((960, 720));
    c_retry.set_remote_fetcher(flaky_fetcher);
    c_retry.set_startup_mod_link(Some(Ok(ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/link.zip").unwrap(),
        sha256: ok_sha.clone(),
    })));
    c_retry.mount(files());
    finish(&mut c_retry);
    assert_eq!(c_retry.mods_probe(), "review:error");
    assert!(c_retry.active_mod().is_none());
    click(&mut c_retry, Action::ReviewRetry);
    finish(&mut c_retry);
    assert_eq!(c_retry.mods_probe(), "review:ready");
    assert!(
        c_retry.active_mod().is_none(),
        "never auto-enable after retry"
    );

    // 2. Combined ?mod= + ?catalog= + #invite= across all three outcomes:
    //    (a) Install & apply succeeds, (b) Install & apply fails, (c) Decline.
    let mut routes = BTreeMap::new();
    routes.insert(CUSTOM_URL.into(), Ok(Bytes::from(catalog_json.to_string())));
    routes.insert(
        "https://catalog.example/mods/link.zip".into(),
        Ok(ok_zip.clone()),
    );
    routes.insert("https://catalog.example/mods/bad.zip".into(), Ok(bad_zip));

    for outcome in ["apply_ok", "apply_fail", "decline"] {
        let mut c = Client::new();
        c.resize((960, 900));
        c.browser_connect = Some(dummy_browser_connect);
        c.set_default_catalog_url(CURATED_URL.into());
        c.set_remote_fetcher(fetcher_from_map(routes.clone()));
        let (mod_url, sha) = if outcome == "apply_fail" {
            ("https://catalog.example/mods/bad.zip", bad_sha.clone())
        } else {
            ("https://catalog.example/mods/link.zip", ok_sha.clone())
        };
        c.set_startup_mod_link(Some(Ok(ModLink {
            url: ValidatedUrl::parse(mod_url).unwrap(),
            sha256: sha,
        })));
        c.set_startup_catalog_url(Some(Ok(ValidatedUrl::parse(CUSTOM_URL).unwrap())));
        c.set_pending_browser_invite(true);
        c.mount(files());
        finish(&mut c);

        // Step 1: ?mod= opens Consent Screen first; ?catalog= and #invite= wait.
        assert_eq!(c.mods_probe(), "review:ready", "outcome={outcome}");
        assert_eq!(c.shell.screen, Screen::Menu);
        assert!(c.editor.is_none());

        match outcome {
            "apply_ok" => {
                click(&mut c, Action::ReviewInstall);
                // Must NOT prematurely open ?catalog= or #invite= while Job::Mod is in flight!
                assert!(c.busy());
                assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Installed);
                assert_eq!(c.shell.screen, Screen::Menu);
                finish(&mut c);
                assert_eq!(c.active_mod().unwrap().name(), "LinkMod");
                // After Done::Mod settles, ?catalog= opens automatically!
                assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Catalog);
                assert_eq!(c.mods_probe(), "catalog:ready");
                assert_eq!(c.shell.screen, Screen::Menu);
            }
            "apply_fail" => {
                click(&mut c, Action::ReviewInstall);
                finish(&mut c);
                // Failed apply keeps Installed tab open with error; does NOT open ?catalog= or #invite= yet.
                assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Installed);
                assert!(c.editor.as_ref().unwrap().error.is_some());
                assert_eq!(c.shell.screen, Screen::Menu);
                // Closing Mod Manager now dispatches ?catalog=.
                click(&mut c, Action::Cancel);
                finish(&mut c);
                assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Catalog);
                assert_eq!(c.mods_probe(), "catalog:ready");
                assert_eq!(c.shell.screen, Screen::Menu);
            }
            "decline" => {
                click(&mut c, Action::ReviewClose);
                finish(&mut c);
                assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Catalog);
                assert_eq!(c.mods_probe(), "catalog:ready");
                assert_eq!(c.shell.screen, Screen::Menu);
            }
            _ => unreachable!(),
        }

        // Closing Catalog dispatches #invite= last.
        click(&mut c, Action::Cancel);
        assert_eq!(c.shell.screen, Screen::Multiplayer, "outcome={outcome}");
        assert!(
            c.net_status.0.contains("Invite received"),
            "outcome={outcome} status={}",
            c.net_status.0
        );
    }
}

#[test]
fn early_mods_click_delayed_hydration_return_to_menu_failed_remount_and_loader_failed() {
    let (old_zip, _) = money_zip("OldSaved", 12500, None);
    let (new_zip, new_sha) = money_zip("NewRemote", 15000, None);
    let catalog_json = json!({
        "schema": 1,
        "name": "Delayed Feed",
        "mods": [{
            "id": "new-remote",
            "name": "NewRemote",
            "author": "Test",
            "version": "1.0.0",
            "summary": "New mod.",
            "target_game": "any",
            "url": "new.zip",
            "bytes": new_zip.len(),
            "sha256": new_sha,
        }]
    });
    let mut routes = BTreeMap::new();
    routes.insert(
        CURATED_URL.into(),
        Ok(Bytes::from(catalog_json.to_string())),
    );
    routes.insert(
        "https://catalog.example/mods/new.zip".into(),
        Ok(new_zip.clone()),
    );

    // 1. Populated store + delayed web hydration + immediate MenuHit::Mod click.
    let mut c = Client::new();
    c.resize((960, 900));
    c.browser_connect = Some(dummy_browser_connect);
    c.set_web_mod_store_attached(true);
    c.set_default_catalog_url(CURATED_URL.into());
    c.set_remote_fetcher(fetcher_from_map(routes.clone()));
    c.set_pending_browser_invite(true);
    c.mount(files());
    finish(&mut c);

    // Click Mods before hydration finishes: queues pending_open_mods without opening empty editor.
    c.menu_press(MenuHit::Mod);
    assert!(c.editor.is_none());
    assert_eq!(c.status, "Loading saved mod library...");

    // Delayed hydration arrives -> restores OldSaved and automatically opens Mods BEFORE #invite=.
    let old_pkg = Arc::new(ModPackage::parse(&old_zip).unwrap());
    c.web_mod_store_loaded(HydrateOutcome::Loaded(Hydrated {
        library: ModLibrary::single(old_pkg.clone()),
        warnings: Vec::new(),
        had_io_error: false,
    }));
    finish(&mut c);
    assert_eq!(c.active_mod().unwrap().name(), "OldSaved");
    assert!(c.editor.is_some());
    assert_eq!(c.shell.screen, Screen::Menu);
    assert_eq!(c.library.entries.len(), 1);

    // Install NewRemote disabled from Catalog -> both OldSaved and NewRemote are preserved.
    click(&mut c, Action::Tab(Tab::Catalog));
    finish(&mut c);
    click(&mut c, Action::CatalogDownload(0));
    finish(&mut c);
    click(&mut c, Action::ReviewAddDisabled);
    assert_eq!(c.library.entries.len(), 2);
    assert_eq!(c.library.entries[0].package.name(), "OldSaved");
    assert_eq!(c.library.entries[1].package.name(), "NewRemote");
    // Simulate restart persistence check via PersistedState round-trip.
    let persisted = PersistedState::from_library(&c.library);
    assert_eq!(persisted.entries.len(), 2);
    click(&mut c, Action::Cancel);
    assert_eq!(c.shell.screen, Screen::Multiplayer);

    // 2. Clean empty hydration restores ready status (does not leave stale loading message).
    let mut c_empty = Client::new();
    c_empty.resize((960, 720));
    c_empty.set_web_mod_store_attached(true);
    c_empty.mount(files());
    finish(&mut c_empty);
    c_empty.menu_press(MenuHit::Mod);
    assert_eq!(c_empty.status, "Loading saved mod library...");
    c_empty.web_mod_store_loaded(HydrateOutcome::Empty);
    assert!(c_empty.editor.is_some());
    click(&mut c_empty, Action::Cancel);
    assert_ne!(c_empty.status, "Loading saved mod library...");
    assert!(
        c_empty.status.contains("Install ready"),
        "{}",
        c_empty.status
    );

    // 3. Delayed hydration arriving while Settings, Saves & Replays, or active Game is open.
    for blocker in ["settings", "files", "game"] {
        let mut cb = Client::new();
        cb.resize((960, 720));
        cb.set_web_mod_store_attached(true);
        cb.set_remote_fetcher(fetcher_from_map(routes.clone()));
        cb.set_startup_mod_link(Some(Ok(ModLink {
            url: ValidatedUrl::parse("https://catalog.example/mods/new.zip").unwrap(),
            sha256: new_sha.clone(),
        })));
        cb.mount(files());
        finish(&mut cb);

        match blocker {
            "settings" => {
                cb.menu_press(MenuHit::Settings);
                assert_eq!(cb.shell.screen, Screen::Settings);
                cb.web_mod_store_loaded(HydrateOutcome::Loaded(Hydrated {
                    library: ModLibrary::single(old_pkg.clone()),
                    warnings: Vec::new(),
                    had_io_error: false,
                }));
                assert!(cb.remote_review.is_none());
                assert!(cb.active_mod().is_none());
                cb.settings_click(SettingsHit::Back);
            }
            "files" => {
                cb.menu_press(MenuHit::Files);
                assert!(cb.files.modal());
                assert!(!cb.idle_menu());
                cb.web_mod_store_loaded(HydrateOutcome::Failed("idb blocked".into()));
                assert!(cb.remote_review.is_none());
                assert!(!cb.mod_store_read_only);
                cb.key(Key::Escape, true);
                assert!(!cb.files.modal());
            }
            "game" => {
                start_match(&mut cb);
                cb.web_mod_store_loaded(HydrateOutcome::Loaded(Hydrated {
                    library: ModLibrary::single(old_pkg.clone()),
                    warnings: Vec::new(),
                    had_io_error: false,
                }));
                assert!(cb.remote_review.is_none());
                cb.session_event(SessionEvent::Leave);
            }
            _ => unreachable!(),
        }

        finish(&mut cb);
        assert_eq!(cb.mods_probe(), "review:ready", "blocker={blocker}");
        if blocker == "files" {
            assert!(cb.mod_store_read_only);
            assert!(matches!(
                cb.mod_persist_notice,
                Some(PersistNotice::ReadOnly(_))
            ));
        } else {
            assert_eq!(
                cb.active_mod().unwrap().name(),
                "OldSaved",
                "blocker={blocker}"
            );
        }
    }

    // 4. Deferred hydration during failed replacement mount (Done::Mounted(Err) & Done::Prepared(Err))
    //    dispatches pending startup AND preserves the replacement mount error diagnostic.
    for prepare_err in [false, true] {
        let mut cf = Client::new();
        cf.resize((960, 720));
        cf.set_web_mod_store_attached(true);
        cf.mount(files());
        finish(&mut cf);
        let vfs_backup = cf.vfs.clone().unwrap();

        // Start a replacement mount, and while busy deliver deferred hydration.
        cf.mount(Vec::new());
        cf.web_mod_store_loaded(HydrateOutcome::Loaded(Hydrated {
            library: ModLibrary::single(old_pkg.clone()),
            warnings: Vec::new(),
            had_io_error: false,
        }));
        let _ = cf.job.take();
        let err_msg = if prepare_err {
            "Replacement rules failed"
        } else {
            "Replacement mount failed"
        };
        if prepare_err {
            cf.done(Done::Prepared(vfs_backup, Err(err_msg.into())));
        } else {
            cf.done(Done::Mounted(Err(err_msg.into())));
        }
        finish(&mut cf);
        assert_eq!(cf.active_mod().unwrap().name(), "OldSaved");
        assert!(
            cf.status.contains(err_msg),
            "prepare_err={prepare_err} status={}",
            cf.status
        );
    }

    // 5. Client::loader_failed() during startup restoration recovers library and resumes startup dispatch.
    let store = seeded_store(&[(&old_zip, true)]);
    let mut cl = Client::new();
    cl.resize((960, 720));
    cl.attach_mod_store(Box::new(store));
    cl.set_remote_fetcher(fetcher_from_map(routes.clone()));
    cl.set_startup_mod_link(Some(Ok(ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/new.zip").unwrap(),
        sha256: new_sha.clone(),
    })));
    cl.mount(files());
    // Run Mount + Prepare only, stopping when startup restore Job::Mod is queued.
    let mount_job = cl.job.take().unwrap();
    complete(&mut cl, mount_job);
    let prep_job = cl.job.take().unwrap();
    complete(&mut cl, prep_job);
    assert!(matches!(cl.job, Some(Job::Mod { .. })));
    assert!(cl.pending_restore_library.is_some());
    let _ = cl.job.take();
    cl.loader_failed();
    assert_eq!(cl.library.entries.len(), 1);
    assert_eq!(cl.library.entries[0].package.name(), "OldSaved");
    assert!(
        cl.status.contains("Saved mods not applied: loader failed"),
        "{}",
        cl.status
    );
    // Pending ?mod= deep link was immediately dispatched after recovery!
    assert!(matches!(cl.job, Some(Job::FetchRemoteMod { .. })));
    // Trigger loader_failed() during the remote fetch -> clean review:error with Retry.
    let _ = cl.job.take();
    cl.loader_failed();
    assert!(!cl.mount_failed);
    assert_eq!(cl.mods_probe(), "review:error");
    let _ = cl.frame();
    assert!(
        cl.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewRetry))
            .is_some()
    );
}

#[test]
fn read_only_protection_archive_io_error_web_remount_write_notices_and_session_only() {
    let (saved_zip, saved_sha) = money_zip("ExistingSaved", 12500, None);
    let (remote_zip, remote_sha) = money_zip("SessionRemote", 15000, None);
    let catalog_json = json!({
        "schema": 1,
        "name": "RO Feed",
        "mods": [{
            "id": "session-remote",
            "name": "SessionRemote",
            "author": "Test",
            "version": "1.0.0",
            "summary": "Remote mod.",
            "target_game": "any",
            "url": "remote.zip",
            "bytes": remote_zip.len(),
            "sha256": remote_sha,
        }]
    });
    let mut routes = BTreeMap::new();
    routes.insert(
        CURATED_URL.into(),
        Ok(Bytes::from(catalog_json.to_string())),
    );
    routes.insert(
        "https://catalog.example/mods/remote.zip".into(),
        Ok(remote_zip.clone()),
    );

    // 1. Populated store whose load_state() fails -> read-only mode, save() NEVER called, notice on both tabs without "Change failed".
    let mem = seeded_store(&[(&saved_zip, true)]);
    mem.set_load_state_error(Some("permission denied".into()));
    let counting = CountingModStore::new(mem.clone());

    let mut c = Client::new();
    c.resize((960, 900));
    c.attach_mod_store(Box::new(counting.clone()));
    c.set_default_catalog_url(CURATED_URL.into());
    c.set_remote_fetcher(fetcher_from_map(routes.clone()));
    c.mount(files());
    finish(&mut c);

    assert!(c.mod_store_read_only);
    assert!(!c.has_persistent_mod_store());
    assert!(matches!(
        c.mod_persist_notice,
        Some(PersistNotice::ReadOnly(_))
    ));

    open_manager(&mut c);
    let installed_text = c.frame().0.texts().join(" ");
    assert!(
        installed_text.contains("Saved mods could not be read"),
        "{installed_text}"
    );
    assert!(
        !installed_text.contains("Change failed"),
        "{installed_text}"
    );

    click(&mut c, Action::Tab(Tab::Catalog));
    finish(&mut c);
    let catalog_text = c.frame().0.texts().join(" ");
    assert!(
        catalog_text.contains("Saved mods could not be read"),
        "{catalog_text}"
    );
    assert!(!catalog_text.contains("Change failed"), "{catalog_text}");

    // Remote install works for session without calling save() or clobbering saved store!
    click(&mut c, Action::CatalogDownload(0));
    finish(&mut c);
    click(&mut c, Action::ReviewInstall);
    finish(&mut c);
    assert_eq!(c.active_mod().unwrap().name(), "SessionRemote");
    assert_eq!(counting.save_calls(), 0);
    mem.set_load_state_error(None);
    assert_eq!(mem.state().unwrap().entries[0].name, "ExistingSaved");
    assert_eq!(mem.zip_keys(), vec![saved_sha.clone()]);

    // 2. Clean load_state() + transient ZipLoad::IoError -> had_io_error keeps read-only protection!
    let mem_io = seeded_store(&[(&saved_zip, false)]);
    mem_io.set_zip_io_error(&saved_sha, Some("transient read error".into()));
    let counting_io = CountingModStore::new(mem_io.clone());

    let mut c_io = Client::new();
    c_io.resize((960, 900));
    c_io.attach_mod_store(Box::new(counting_io.clone()));
    c_io.set_remote_fetcher(fetcher_from_map(routes.clone()));
    c_io.set_startup_mod_link(Some(Ok(ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/remote.zip").unwrap(),
        sha256: remote_sha.clone(),
    })));
    c_io.mount(files());
    finish(&mut c_io);
    assert!(c_io.mod_store_read_only);
    assert!(matches!(
        c_io.mod_persist_notice,
        Some(PersistNotice::ReadOnly(ref m)) if m.contains("Some saved mods could not be read")
    ));
    click(&mut c_io, Action::ReviewAddDisabled);
    assert_eq!(counting_io.save_calls(), 0);
    assert_eq!(mem_io.zip_keys(), vec![saved_sha.clone()]);

    // 3. Delayed failed hydration -> web remount rearms hydration BEFORE startup dispatch while retaining read-only -> clean replacement load clears read-only.
    let mut c_remount = Client::new();
    c_remount.resize((960, 900));
    c_remount.set_web_mod_store_attached(true);
    c_remount.set_remote_fetcher(fetcher_from_map(routes.clone()));
    c_remount.mount(files());
    finish(&mut c_remount);
    c_remount.web_mod_store_loaded(HydrateOutcome::Failed("idb busy".into()));
    assert!(c_remount.mod_store_read_only);

    // Queue a deep link, then remount a fresh folder -> Done::Prepared rearms hydration BEFORE dispatching deep link!
    c_remount.set_startup_mod_link(Some(Ok(ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/remote.zip").unwrap(),
        sha256: remote_sha.clone(),
    })));
    c_remount.mount(files());
    finish(&mut c_remount);
    assert!(c_remount.take_needs_web_mod_reload());
    assert!(
        c_remount.mod_store_read_only,
        "retain read-only until clean reload"
    );
    assert!(
        c_remount.remote_review.is_none(),
        "must wait for replacement hydration"
    );

    // Replacement load succeeds cleanly -> clears read-only -> opens pending review -> accepts cleanly!
    c_remount.web_mod_store_loaded(HydrateOutcome::Empty);
    finish(&mut c_remount);
    assert!(!c_remount.mod_store_read_only);
    assert!(c_remount.has_persistent_mod_store());
    assert_eq!(c_remount.mods_probe(), "review:ready");
    click(&mut c_remount, Action::ReviewAddDisabled);
    assert_eq!(c_remount.library.entries.len(), 1);
    assert!(c_remount.mod_persist_notice.is_none());

    // 4. Failing native ModStore::save() & web mod_persist_failed / mod_persist_succeeded.
    let fail_mem = MemoryModStore::new();
    fail_mem.set_save_error(Some("disk full".into()));
    let mut c_wf = Client::new();
    c_wf.resize((960, 900));
    c_wf.attach_mod_store(Box::new(fail_mem.clone()));
    c_wf.set_default_catalog_url(CURATED_URL.into());
    c_wf.set_remote_fetcher(fetcher_from_map(routes.clone()));
    c_wf.mount(files());
    finish(&mut c_wf);

    open_manager(&mut c_wf);
    click(&mut c_wf, Action::Tab(Tab::Catalog));
    finish(&mut c_wf);
    click(&mut c_wf, Action::CatalogDownload(0));
    finish(&mut c_wf);
    click(&mut c_wf, Action::ReviewAddDisabled);
    assert!(matches!(
        c_wf.mod_persist_notice,
        Some(PersistNotice::WriteFailed(ref m)) if m.contains("disk full")
    ));
    let cat_text = c_wf.frame().0.texts().join(" ");
    assert!(
        cat_text.contains("disk full") && !cat_text.contains("Change failed"),
        "{cat_text}"
    );
    click(&mut c_wf, Action::Tab(Tab::Installed));
    let inst_text = c_wf.frame().0.texts().join(" ");
    assert!(
        inst_text.contains("disk full") && !inst_text.contains("Change failed"),
        "{inst_text}"
    );

    // Clearing save error and applying clears PersistNotice::WriteFailed.
    fail_mem.set_save_error(None);
    click(&mut c_wf, Action::Toggle(0));
    click(&mut c_wf, Action::Apply);
    finish(&mut c_wf);
    assert!(c_wf.mod_persist_notice.is_none());

    // Generation-tagged web write failure/success semantics via ModSaveTracker.
    let mut c_web = base_with_fetcher(fetcher_from_map(routes.clone()));
    c_web.set_web_mod_store_attached(true);
    c_web.web_mod_store_loaded(HydrateOutcome::Empty);
    assert_eq!(c_web.persist_notice_kind(), "none");

    let mut tracker = ModSaveTracker::default();
    let g1 = tracker.begin();
    assert!(tracker.finish(g1, Err("quota exceeded".into()), &mut c_web));
    assert!(matches!(
        c_web.mod_persist_notice,
        Some(PersistNotice::WriteFailed(ref m)) if m.contains("quota exceeded")
    ));
    assert_eq!(c_web.persist_notice_kind(), "write_failed");

    // Newer Ok clears WriteFailed; older stale Err arriving afterwards is ignored
    // and must NOT restore PersistNotice::WriteFailed.
    let g2 = tracker.begin();
    let g3 = tracker.begin();
    assert!(tracker.finish(g3, Ok(()), &mut c_web));
    assert!(c_web.mod_persist_notice.is_none());
    assert_eq!(c_web.persist_notice_kind(), "none");
    assert!(!tracker.finish(g2, Err("stale conflict".into()), &mut c_web));
    assert!(c_web.mod_persist_notice.is_none());
    assert_eq!(c_web.persist_notice_kind(), "none");

    // Older stale Ok arriving after a newer Err must NOT clear PersistNotice::WriteFailed.
    let g4 = tracker.begin();
    let g5 = tracker.begin();
    assert!(tracker.finish(g5, Err("tab conflict".into()), &mut c_web));
    assert_eq!(c_web.persist_notice_kind(), "write_failed");
    assert!(!tracker.finish(g4, Ok(()), &mut c_web));
    assert_eq!(c_web.persist_notice_kind(), "write_failed");

    // Read-only notice is neither overwritten by mod_persist_failed nor cleared by mod_persist_succeeded.
    c_web.mod_store_read_only = true;
    c_web.mod_persist_notice = Some(PersistNotice::ReadOnly("read-only".into()));
    assert_eq!(c_web.persist_notice_kind(), "readonly");
    let g6 = tracker.begin();
    assert!(tracker.finish(g6, Err("stale write failure".into()), &mut c_web));
    let g7 = tracker.begin();
    assert!(tracker.finish(g7, Ok(()), &mut c_web));
    assert_eq!(
        c_web.mod_persist_notice,
        Some(PersistNotice::ReadOnly("read-only".into()))
    );
    assert_eq!(c_web.persist_notice_kind(), "readonly");

    // 5. Session without attached store discloses session-only before acceptance and after commit.
    let mut c_nostore = base_with_fetcher(fetcher_from_map(routes));
    assert!(!c_nostore.has_persistent_mod_store());
    c_nostore.set_startup_mod_link(Some(Ok(ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/remote.zip").unwrap(),
        sha256: remote_sha,
    })));
    c_nostore.dispatch_pending_startup();
    finish(&mut c_nostore);
    let review_text = c_nostore.frame().0.texts().join(" ");
    assert!(
        review_text.contains("Session-only: changes are not saved to local storage."),
        "{review_text}"
    );
    click(&mut c_nostore, Action::ReviewAddDisabled);
    assert_eq!(
        c_nostore.mod_persist_notice,
        Some(PersistNotice::NoStore(
            "Session-only: changes are not saved to local storage.".into()
        ))
    );
    assert_eq!(c_nostore.persist_notice_kind(), "nostore");
    assert!(
        c_nostore
            .status
            .contains("Session-only: changes are not saved to local storage."),
        "{}",
        c_nostore.status
    );
}

#[test]
fn remote_review_modal_routing_scroll_invalidation_input_safety_and_mobile_keyboard() {
    let (mod_zip, mod_sha) = full_capabilities_zip("ModalMod");
    let catalog_json = json!({
        "schema": 1,
        "name": "Mobile Feed",
        "mods": [{
            "id": "modal-mod",
            "name": "ModalMod",
            "author": "Test",
            "version": "1.0.0",
            "summary": "Modal and mobile test.",
            "target_game": "any",
            "url": "modal.zip",
            "bytes": mod_zip.len(),
            "sha256": mod_sha,
        }]
    });
    let mut routes = BTreeMap::new();
    routes.insert(
        CURATED_URL.into(),
        Ok(Bytes::from(catalog_json.to_string())),
    );
    routes.insert("https://catalog.example/mods/modal.zip".into(), Ok(mod_zip));

    let mut c = base_with_fetcher(fetcher_from_map(routes));

    // 1. Downloading modal blocks synthetic key replays, ignores non-review MenuHits,
    //    routes Escape exclusively to close_remote_review even while busy, and ignores stale completions.
    c.set_startup_mod_link(Some(Ok(ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/modal.zip").unwrap(),
        sha256: mod_sha.clone(),
    })));
    c.dispatch_pending_startup();
    assert!(c.busy() && c.remote_review.is_some());
    assert_eq!(c.mods_probe(), "review:downloading");

    let stale_job = c.job.take().unwrap();
    c.key_event(Key::Enter, true, true); // synthetic blocked
    c.menu_press(MenuHit::Skirmish);
    c.menu_press(MenuHit::Quit);
    assert_eq!(c.shell.screen, Screen::Menu);
    assert!(!c.quit);
    assert!(c.remote_review.is_some());

    // Escape closes RemoteReview even while busy.
    c.key(Key::Escape, true);
    assert!(c.remote_review.is_none());
    assert!(!c.busy());

    // Stale completion after cancel is discarded completely.
    complete(&mut c, stale_job);
    assert!(c.remote_review.is_none());
    assert!(c.library.entries.is_empty());

    // 2. Stage transition calls reset_mod_controls(), and scrolling clears menu_targets.list while preserving stops.
    c.resize((320, 260));
    c.set_startup_mod_link(Some(Ok(ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/modal.zip").unwrap(),
        sha256: mod_sha,
    })));
    c.dispatch_pending_startup();
    let _ = c.frame();
    if c.scroll_metrics.max_scroll() > 0 {
        c.scroll_screen(c.scroll_metrics.max_scroll());
        let _ = c.frame();
    }
    assert!(!c.menu_targets.list.is_empty());
    finish(&mut c);
    assert_eq!(c.mods_probe(), "review:ready");
    // Immediately after Downloading -> Review transition, reset_mod_controls() cleared targets & focus.
    assert!(c.menu_targets.list.is_empty());
    assert!(c.menu_focus.at.is_none());

    // Render overflowing compact review dialog and test scroll invalidation.
    let _ = c.frame();
    assert!(
        c.scroll_metrics.max_scroll() > 0,
        "compact review should overflow"
    );
    // Scroll down so buttons become visible, render, grab a button, then scroll away.
    c.scroll_screen(c.scroll_metrics.max_scroll());
    let _ = c.frame();
    let btn_rect = c
        .menu_targets
        .rect_of(&MenuHit::Manage(Action::ReviewClose))
        .unwrap();
    let btn_pt = c.ui_scale().rect(btn_rect).centre();
    assert!(!c.menu_targets.list.is_empty());
    assert!(!c.menu_targets.stops.is_empty());

    c.pointer_down(Button::Left, btn_pt);
    c.scroll_screen(-40);
    assert!(
        c.menu_targets.list.is_empty(),
        "scrolling RemoteReview must immediately clear hit list"
    );
    assert!(
        !c.menu_targets.stops.is_empty(),
        "scrolling RemoteReview must preserve Tab stops"
    );
    // Releasing pointer before redraw cannot activate stale target!
    c.pointer_up(Button::Left, btn_pt, Modifiers::default());
    assert!(c.remote_review.is_some());

    // Synthetic Enter in Review stage is also blocked.
    c.key_event(Key::Enter, true, true);
    assert!(c.remote_review.is_some());
    assert!(c.library.entries.is_empty());
    c.key(Key::Escape, true);
    assert!(c.remote_review.is_none());

    // 3. Mobile keyboard hooks & tags (distinct from MAP_SEED_FIELD = 7).
    assert_eq!(MAP_SEED_FIELD, 7);
    assert_eq!(MOD_CATALOG_SEARCH_FIELD, 8);
    assert_eq!(MOD_CATALOG_FEED_FIELD, 9);

    c.resize((320, 480));
    c.touch_seen = true;
    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    finish(&mut c);

    // Search field hooks.
    click(&mut c, Action::CatalogSearchField);
    let _ = c.frame();
    assert_eq!(
        c.active_text(),
        Some((MOD_CATALOG_SEARCH_FIELD, String::new()))
    );
    assert_eq!(c.active_text_max_len(), Some(64));
    assert_eq!(c.enter_key_hint(), "search");
    assert!(c.active_typing_rect().is_some());

    c.set_mobile_text("modal\x07test");
    assert_eq!(
        c.active_text(),
        Some((MOD_CATALOG_SEARCH_FIELD, "modaltest".into()))
    );
    c.set_insets(SafeArea::ZERO, 260);
    assert!(c.pending_typing_scroll);
    let _ = c.frame();
    assert!(
        !c.pending_typing_scroll,
        "catalog_frame must consume pending_typing_scroll"
    );
    c.dismiss_typing();
    assert!(c.active_text().is_none());

    // Feed URL field hooks.
    c.set_insets(SafeArea::ZERO, 0);
    let _ = c.frame();
    click(&mut c, Action::CatalogToggleAddFeed);
    let _ = c.frame();
    assert_eq!(
        c.active_text(),
        Some((MOD_CATALOG_FEED_FIELD, String::new()))
    );
    assert_eq!(c.active_text_max_len(), Some(1024));
    assert_eq!(c.enter_key_hint(), "go");
    assert!(c.active_typing_rect().is_some());

    c.set_mobile_text("https://custom.example/feed.json");
    assert_eq!(
        c.active_text(),
        Some((
            MOD_CATALOG_FEED_FIELD,
            "https://custom.example/feed.json".into()
        ))
    );
    c.set_insets(SafeArea::ZERO, 260);
    assert!(c.pending_typing_scroll);
    let _ = c.frame();
    assert!(!c.pending_typing_scroll);
    c.dismiss_typing();
    assert!(c.active_text().is_none());

    // Constrained landscape viewport (640x360) with soft keyboard inset (220px):
    // hiding the footer & collapsing toolbar keeps viewport >= BUTTON so BOTH
    // CatalogSearchField (tag 8) and CatalogFeedUrlField (tag 9) fit completely inside viewport.
    c.set_insets(SafeArea::ZERO, 0);
    c.resize((640, 360));
    c.touch_seen = true;
    let _ = c.frame();

    // CatalogSearchField (tag 8) under landscape soft keyboard.
    c.catalog.reveal = Some(Action::CatalogSearchField);
    click(&mut c, Action::CatalogSearchField);
    let _ = c.frame();
    assert_eq!(
        c.active_text().map(|(tag, _)| tag),
        Some(MOD_CATALOG_SEARCH_FIELD)
    );
    c.set_insets(SafeArea::ZERO, 220);
    assert!(c.pending_typing_scroll);
    let _ = c.frame();
    assert!(!c.pending_typing_scroll);
    let search_vp = c.scroll_metrics.viewport;
    assert!(
        search_vp.h >= 44,
        "landscape search viewport too short: {search_vp:?}"
    );
    let search_rect = c.active_typing_rect().expect("search typing rect");
    assert_eq!(
        search_rect.intersect(&search_vp),
        search_rect,
        "search rect {search_rect:?} must fit completely inside viewport {search_vp:?}"
    );
    c.dismiss_typing();

    // CatalogFeedUrlField (tag 9) under landscape soft keyboard.
    c.set_insets(SafeArea::ZERO, 0);
    c.catalog.reveal = Some(Action::CatalogFeedUrlField);
    let _ = c.frame();
    click(&mut c, Action::CatalogFeedUrlField);
    let _ = c.frame();
    assert_eq!(
        c.active_text().map(|(tag, _)| tag),
        Some(MOD_CATALOG_FEED_FIELD)
    );
    c.set_insets(SafeArea::ZERO, 220);
    assert!(c.pending_typing_scroll);
    let _ = c.frame();
    assert!(!c.pending_typing_scroll);
    let feed_vp = c.scroll_metrics.viewport;
    assert!(
        feed_vp.h >= 44,
        "landscape feed URL viewport too short: {feed_vp:?}"
    );
    let feed_rect = c.active_typing_rect().expect("feed URL typing rect");
    assert_eq!(
        feed_rect.intersect(&feed_vp),
        feed_rect,
        "feed URL rect {feed_rect:?} must fit completely inside viewport {feed_vp:?}"
    );
    c.dismiss_typing();
    assert!(c.active_text().is_none());
}

#[test]
fn remote_mod_rejection_paths_cover_all_error_categories() {
    let garbage = Bytes::from_static(b"NOT A ZIP FILE AT ALL");
    let garbage_sha = sha256_hex(&garbage);
    let wrong_sha = "0".repeat(64);
    assert_ne!(garbage_sha, wrong_sha);

    let future_schema_zip =
        Bytes::from(zip(&[("mod.json", br#"{"schema":99,"name":"FutureMod"}"#)]));
    let future_schema_sha = sha256_hex(&future_schema_zip);

    let (valid_zip, valid_sha) = money_zip("SmallMod", 12000, None);

    let mut routes = BTreeMap::new();
    routes.insert(
        "https://catalog.example/mismatch.zip".into(),
        Ok(garbage.clone()),
    );
    routes.insert("https://catalog.example/badzip.zip".into(), Ok(garbage));
    routes.insert(
        "https://catalog.example/schema99.zip".into(),
        Ok(future_schema_zip),
    );
    routes.insert(
        "https://catalog.example/valid.zip".into(),
        Ok(valid_zip.clone()),
    );
    routes.insert(
        "https://catalog.example/huge.zip".into(),
        Err(FetchError::TooLarge {
            limit: mod_package::MAX_BYTES,
        }),
    );
    routes.insert(
        "https://catalog.example/redir.zip".into(),
        Err(FetchError::Redirect(
            "Redirects are not allowed for remote mod downloads; use the direct HTTPS URL.".into(),
        )),
    );
    routes.insert(
        "https://catalog.example/cors.zip".into(),
        Err(FetchError::CorsOrNetwork("blocked".into())),
    );
    routes.insert(
        "https://catalog.example/missing.zip".into(),
        Err(FetchError::HttpStatus(404)),
    );

    let mut c = base_with_fetcher(fetcher_from_map(routes));

    // 1. SHA-256 mismatch with non-ZIP garbage MUST fail on checksum BEFORE ZIP unpacking!
    c.start_remote_mod_download(RemoteModRequest {
        url: ValidatedUrl::parse("https://catalog.example/mismatch.zip").unwrap(),
        expected_sha256: wrong_sha,
        expected_bytes: None,
        label: None,
        catalog_meta: None,
    });
    finish(&mut c);
    assert_eq!(c.mods_probe(), "review:error");
    let text = flattened_text(&c.frame().0);
    assert!(
        text.contains("CHECKSUM MISMATCH") && text.contains("SHA-256"),
        "{text}"
    );
    assert!(!text.contains("INVALID MOD PACKAGE"), "{text}");
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewRetry))
            .is_none()
    );
    click(&mut c, Action::ReviewClose);

    // 2. Invalid ZIP with matching SHA-256 -> INVALID MOD PACKAGE.
    c.start_remote_mod_download(RemoteModRequest {
        url: ValidatedUrl::parse("https://catalog.example/badzip.zip").unwrap(),
        expected_sha256: garbage_sha,
        expected_bytes: None,
        label: None,
        catalog_meta: None,
    });
    finish(&mut c);
    let text = flattened_text(&c.frame().0);
    assert!(text.contains("INVALID MOD PACKAGE"), "{text}");
    click(&mut c, Action::ReviewClose);

    // 3. Unsupported manifest schema (99) with matching SHA-256 -> INVALID MOD PACKAGE.
    c.start_remote_mod_download(RemoteModRequest {
        url: ValidatedUrl::parse("https://catalog.example/schema99.zip").unwrap(),
        expected_sha256: future_schema_sha,
        expected_bytes: None,
        label: None,
        catalog_meta: None,
    });
    finish(&mut c);
    let text = flattened_text(&c.frame().0);
    assert!(text.contains("INVALID MOD PACKAGE"), "{text}");
    click(&mut c, Action::ReviewClose);

    // 4. Declared catalog bytes mismatch -> SIZE MISMATCH.
    c.start_remote_mod_download(RemoteModRequest {
        url: ValidatedUrl::parse("https://catalog.example/valid.zip").unwrap(),
        expected_sha256: valid_sha.clone(),
        expected_bytes: Some(valid_zip.len() as u32 + 123),
        label: Some("SmallMod".into()),
        catalog_meta: None,
    });
    finish(&mut c);
    let text = flattened_text(&c.frame().0);
    assert!(text.contains("SIZE MISMATCH"), "{text}");
    click(&mut c, Action::ReviewClose);

    // 5. Transport errors: TooLarge, Redirect, CorsOrNetwork, HttpStatus(404).
    for (url, expected_substr, expect_retry) in [
        ("https://catalog.example/huge.zip", "64 MiB", false),
        (
            "https://catalog.example/redir.zip",
            "Redirects are not allowed",
            false,
        ),
        (
            "https://catalog.example/cors.zip",
            "CORS Access-Control-Allow-Origin",
            true,
        ),
        ("https://catalog.example/missing.zip", "HTTP 404", false),
    ] {
        c.start_remote_mod_download(RemoteModRequest {
            url: ValidatedUrl::parse(url).unwrap(),
            expected_sha256: valid_sha.clone(),
            expected_bytes: None,
            label: None,
            catalog_meta: None,
        });
        finish(&mut c);
        assert_eq!(c.mods_probe(), "review:error", "url={url}");
        let text = flattened_text(&c.frame().0);
        assert!(text.contains(expected_substr), "url={url} text={text}");
        assert_eq!(
            c.menu_targets
                .rect_of(&MenuHit::Manage(Action::ReviewRetry))
                .is_some(),
            expect_retry,
            "url={url}"
        );
        click(&mut c, Action::ReviewClose);
    }

    // 6. Missing sha256 and non-HTTPS URL deep-link validation errors.
    for query in [
        "?mod=https://catalog.example/valid.zip",
        &format!("?mod=http://catalog.example/valid.zip&sha256={valid_sha}"),
    ] {
        let parsed = parse_startup_params(query, None);
        assert!(matches!(parsed.mod_link, Some(Err(_))), "query={query}");
        c.set_startup_mod_link(parsed.mod_link);
        c.dispatch_pending_startup();
        assert_eq!(c.mods_probe(), "review:error", "query={query}");
        let text = flattened_text(&c.frame().0);
        assert!(
            text.contains("INVALID MOD LINK"),
            "query={query} text={text}"
        );
        assert!(
            c.menu_targets
                .rect_of(&MenuHit::Manage(Action::ReviewRetry))
                .is_none()
        );
        click(&mut c, Action::ReviewClose);
    }
    assert!(c.library.entries.is_empty());
    assert!(c.active_mod().is_none());
}

#[test]
fn incompatible_mod_replacement_disclosure_by_name_and_effective_id_clean_and_dirty() {
    let (existing_by_name, _) = money_zip("NamedPack", 12500, None);
    let (existing_by_id, _) =
        money_zip("Legacy Label", 13000, Some(json!({"id": "shared-mod-id"})));
    let (existing_enabled, _) = money_zip("EnabledPack", 13500, None);

    let (incompat_by_name, incompat_name_sha) =
        money_zip("NamedPack", 14000, Some(json!({"target_game": "free"})));
    let (incompat_by_id, incompat_id_sha) = money_zip(
        "Renamed Free Edition",
        14500,
        Some(json!({"id": "shared-mod-id", "target_game": "free"})),
    );
    let (incompat_enabled, incompat_enabled_sha) =
        money_zip("EnabledPack", 15000, Some(json!({"target_game": "free"})));

    let mut routes = BTreeMap::new();
    routes.insert(
        "https://catalog.example/mods/incompat-name.zip".into(),
        Ok(incompat_by_name),
    );
    routes.insert(
        "https://catalog.example/mods/incompat-id.zip".into(),
        Ok(incompat_by_id),
    );
    routes.insert(
        "https://catalog.example/mods/incompat-enabled.zip".into(),
        Ok(incompat_enabled),
    );

    let store = seeded_store(&[
        (&existing_by_name, false),
        (&existing_by_id, false),
        (&existing_enabled, true),
    ]);

    let mut c = Client::new();
    c.resize((960, 900));
    c.attach_mod_store(Box::new(store));
    c.set_default_catalog_url(CURATED_URL.into());
    c.set_remote_fetcher(fetcher_from_map(routes));
    c.mount(files());
    finish(&mut c);
    assert_eq!(c.library.entries.len(), 3);
    assert!(!c.has_pending_selection());

    let open_review = |c: &mut Client, url: &str, sha: &str| {
        c.start_remote_mod_download(RemoteModRequest {
            url: ValidatedUrl::parse(url).unwrap(),
            expected_sha256: sha.to_owned(),
            expected_bytes: None,
            label: None,
            catalog_meta: None,
        });
        finish(c);
        assert_eq!(c.mods_probe(), "review:ready");
        flattened_text(&c.frame().0)
    };

    // 1. Clean state: incompatible replacement by matching name (disabled installed mod).
    let text = open_review(
        &mut c,
        "https://catalog.example/mods/incompat-name.zip",
        &incompat_name_sha,
    );
    assert!(
        text.contains("NamedPack targets Free Pack, not Yuri's Revenge."),
        "{text}"
    );
    assert!(
        text.contains("Replaces existing 'NamedPack' in your library."),
        "{text}"
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewInstall))
            .is_none()
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewAddDisabled))
            .is_some()
    );
    click(&mut c, Action::ReviewClose);

    // 2. Clean state: incompatible replacement by matching effective_id (disabled installed mod).
    let text = open_review(
        &mut c,
        "https://catalog.example/mods/incompat-id.zip",
        &incompat_id_sha,
    );
    assert!(
        text.contains("Renamed Free Edition targets Free Pack, not Yuri's Revenge."),
        "{text}"
    );
    assert!(
        text.contains("Replaces existing 'Legacy Label' in your library."),
        "{text}"
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewInstall))
            .is_none()
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewAddDisabled))
            .is_some()
    );
    click(&mut c, Action::ReviewClose);

    // 3. Clean state: incompatible replacement of currently enabled installed mod.
    let text = open_review(
        &mut c,
        "https://catalog.example/mods/incompat-enabled.zip",
        &incompat_enabled_sha,
    );
    assert!(
        text.contains("EnabledPack targets Free Pack, not Yuri's Revenge."),
        "{text}"
    );
    assert!(
        text.contains("Replaces existing 'EnabledPack' in your library."),
        "{text}"
    );
    assert!(
        text.contains("Replaces currently enabled 'EnabledPack'. Disable it in Mods first."),
        "{text}"
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewInstall))
            .is_none()
    );
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::ReviewAddDisabled))
            .is_none()
    );
    click(&mut c, Action::ReviewClose);

    // 4. Dirty draft: incompatible replacements by BOTH name and effective_id show
    //    incompatibility, replacement, AND dirty-draft staging disclosures together.
    open_manager(&mut c);
    click(&mut c, Action::Toggle(2)); // Disable EnabledPack in draft -> dirty!
    assert!(c.has_pending_selection());

    let text = open_review(
        &mut c,
        "https://catalog.example/mods/incompat-name.zip",
        &incompat_name_sha,
    );
    assert!(
        text.contains("NamedPack targets Free Pack, not Yuri's Revenge."),
        "{text}"
    );
    assert!(
        text.contains("Replaces existing 'NamedPack' in your library."),
        "{text}"
    );
    assert!(
        text.contains(
            "You have unapplied mod changes. Accepting stages this mod in Mods for explicit Apply."
        ),
        "{text}"
    );
    click(&mut c, Action::ReviewClose);

    let text = open_review(
        &mut c,
        "https://catalog.example/mods/incompat-id.zip",
        &incompat_id_sha,
    );
    assert!(
        text.contains("Renamed Free Edition targets Free Pack, not Yuri's Revenge."),
        "{text}"
    );
    assert!(
        text.contains("Replaces existing 'Legacy Label' in your library."),
        "{text}"
    );
    assert!(
        text.contains(
            "You have unapplied mod changes. Accepting stages this mod in Mods for explicit Apply."
        ),
        "{text}"
    );
    click(&mut c, Action::ReviewClose);
}

#[test]
fn local_rules_mode_still_dispatches_pending_browser_invite() {
    let rule = json!({"schema":1,"mode":"patch","sim":{"general":{"economy":{
        "min_money":2000, "max_money":26000, "money":12500, "money_increment":500, "crates":false
    }}}})
    .to_string();

    let mut c = Client::new();
    c.resize((960, 720));
    c.rule_files.push("setup.jsonc", rule).unwrap();
    c.browser_connect = Some(dummy_browser_connect);
    c.set_pending_browser_invite(true);
    c.set_startup_mod_link(Some(Ok(ModLink {
        url: ValidatedUrl::parse("https://catalog.example/mods/ignored.zip").unwrap(),
        sha256: "a".repeat(64),
    })));
    c.mount(files());
    finish(&mut c);

    assert!(!c.offer_mod());
    assert!(c.remote_review.is_none());
    assert_eq!(c.shell.screen, Screen::Multiplayer);
    assert!(
        c.net_status.0.contains("Invite received"),
        "status={}",
        c.net_status.0
    );

    // Benchmark mode still suppresses browser invites.
    let mut cb = Client::new();
    cb.resize((960, 720));
    cb.benchmark = true;
    cb.browser_connect = Some(dummy_browser_connect);
    cb.set_pending_browser_invite(true);
    cb.mount(files());
    finish(&mut cb);
    assert_eq!(cb.shell.screen, Screen::Menu);
}

#[test]
fn cancelling_inflight_catalog_fetch_via_installed_tab_preserves_dirty_draft() {
    let (keep_zip, _) = money_zip("KeepMe", 12500, None);
    let catalog_json = json!({
        "schema": 1,
        "name": "Stalled Feed",
        "mods": []
    });
    let mut routes = BTreeMap::new();
    routes.insert(
        CURATED_URL.into(),
        Ok(Bytes::from(catalog_json.to_string())),
    );

    let store = seeded_store(&[(&keep_zip, false)]);
    let mut c = Client::new();
    c.resize((960, 720));
    c.attach_mod_store(Box::new(store));
    c.set_default_catalog_url(CURATED_URL.into());
    c.set_remote_fetcher(fetcher_from_map(routes));
    c.mount(files());
    finish(&mut c);

    // Dirty the draft by toggling KeepMe enabled without applying.
    open_manager(&mut c);
    click(&mut c, Action::Toggle(0));
    assert!(c.has_pending_selection());
    assert!(c.editor.as_ref().unwrap().draft.entries[0].enabled);

    // Open Catalog tab -> starts Job::FetchCatalog (busy == true).
    click(&mut c, Action::Tab(Tab::Catalog));
    assert!(c.busy());
    assert_eq!(c.mods_probe(), "catalog:loading");
    let stale_job = c.job.take().expect("in-flight catalog fetch job");

    // Installed tab stays enabled while busy; clicking it cancels fetch and keeps dirty draft!
    let _ = c.frame();
    assert!(
        c.menu_targets
            .rect_of(&MenuHit::Manage(Action::Tab(Tab::Installed)))
            .is_some()
    );
    click(&mut c, Action::Tab(Tab::Installed));
    assert!(!c.busy());
    assert!(c.catalog.active_fetch_id.is_none());
    assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Installed);
    assert!(c.has_pending_selection());
    assert!(c.editor.as_ref().unwrap().draft.entries[0].enabled);

    // Late completion of the cancelled fetch is ignored without touching draft or tab.
    complete(&mut c, stale_job);
    assert_eq!(c.editor.as_ref().unwrap().tab, Tab::Installed);
    assert!(c.editor.as_ref().unwrap().draft.entries[0].enabled);
}

#[test]
fn desktop_catalog_refresh_focus_mark_is_drawn_unclipped() {
    let catalog_json = json!({
        "schema": 1,
        "name": "Focus Feed",
        "mods": []
    });
    let mut routes = BTreeMap::new();
    routes.insert(
        CURATED_URL.into(),
        Ok(Bytes::from(catalog_json.to_string())),
    );
    let mut c = base_with_fetcher(fetcher_from_map(routes));
    assert!(!Action::CatalogRefresh.in_list());
    assert!(Action::CatalogRetry.in_list());

    open_manager(&mut c);
    click(&mut c, Action::Tab(Tab::Catalog));
    finish(&mut c);

    // Tab 1 -> Installed, Tab 2 -> desktop sticky toolbar Refresh (Action::CatalogRefresh).
    let _ = c.frame();
    c.key(Key::Tab, true);
    c.key(Key::Tab, false);
    let _ = c.frame();
    c.key(Key::Tab, true);
    c.key(Key::Tab, false);
    assert_eq!(
        c.menu_focus.at,
        Some(MenuHit::Manage(Action::CatalogRefresh))
    );

    let (draw, _) = c.frame();
    let ref_rect = c
        .menu_targets
        .rect_of(&MenuHit::Manage(Action::CatalogRefresh))
        .expect("desktop CatalogRefresh rect");
    assert!(
        ref_rect.bottom() <= c.scroll_metrics.viewport.y,
        "desktop CatalogRefresh {ref_rect:?} should be above viewport {:?}",
        c.scroll_metrics.viewport
    );
    assert!(
        draw.prims.iter().any(|p| matches!(
            p,
            Prim::Frame { rect, rgba } if *rgba == colour::FOCUS && *rect == ref_rect.inset(-2)
        )),
        "desktop CatalogRefresh focus mark must be drawn unclipped outside Prim::Clip"
    );
}

#[test]
fn deferred_empty_hydration_restores_ready_status_after_leaving_settings() {
    let mut c = Client::new();
    c.resize((960, 720));
    c.set_web_mod_store_attached(true);
    c.mount(files());
    finish(&mut c);

    // Click Mods before hydration -> shows loading status and queues pending_open_mods.
    c.menu_press(MenuHit::Mod);
    assert!(c.editor.is_none());
    assert_eq!(c.status, "Loading saved mod library...");

    // Open Settings, then deliver HydrateOutcome::Empty while away from the idle menu.
    c.menu_press(MenuHit::Settings);
    assert_eq!(c.shell.screen, Screen::Settings);
    c.web_mod_store_loaded(HydrateOutcome::Empty);
    assert!(
        !c.mod_store_restored,
        "Empty outcome must defer until returning to idle menu"
    );
    assert!(c.editor.is_none());

    // Closing Settings settles deferred Empty hydration (restoring ready status) and opens Mods.
    c.settings_click(SettingsHit::Back);
    assert!(c.mod_store_restored);
    assert!(c.editor.is_some());

    // Closing Mods leaves the menu with the restored ready status, never stale loading status.
    click(&mut c, Action::Cancel);
    assert_ne!(c.status, "Loading saved mod library...");
    assert!(
        c.status.starts_with("Install ready:"),
        "status={}",
        c.status
    );
}

#[test]
fn consent_discloses_libraries_and_requires_a_complete_set_before_activation() {
    let list = crate::game::mod_package::tests::libraries::chain(b"return {n=7}");
    let archive = |i: usize| &list.entries[i].package.archive;
    for (i, label) in [(0, "Lua modules"), (2, "Requires middle version 2")] {
        let url = "https://catalog.example/mods/link.zip";
        let store = MemoryModStore::new();
        let mut c = Client::new();
        c.resize((960, 1100));
        c.attach_mod_store(Box::new(store.clone()));
        c.set_remote_fetcher(fetcher_from_map(BTreeMap::from([(
            url.into(),
            Ok(archive(i).clone()),
        )])));
        c.set_startup_mod_link(Some(Ok(ModLink {
            url: ValidatedUrl::parse(url).unwrap(),
            sha256: sha256_hex(archive(i)),
        })));
        c.mount(files());
        finish(&mut c);
        assert_eq!(c.mods_probe(), "review:ready");
        let text = flattened_text(&c.frame().0);
        assert!(
            text.contains(label) && !text.contains("No Lua scripts"),
            "{text}"
        );
        if i == 0 {
            click(&mut c, Action::ReviewAddDisabled);
            assert!(!c.library.entries[0].enabled);
        } else {
            click(&mut c, Action::ReviewInstall);
            assert!(c.editor.as_ref().unwrap().preview.is_err());
            assert!(c.library.entries.is_empty());
            assert!(store.state().is_none());
        }
        assert!(c.active_mod().is_none());
    }
    let store = seeded_store(&[(archive(0), true), (archive(1), true), (archive(2), true)]);
    let mut c = Client::new();
    c.attach_mod_store(Box::new(store));
    c.mount(files());
    finish(&mut c);
    assert_eq!(c.active_mod().unwrap().packages.len(), 3);
}
