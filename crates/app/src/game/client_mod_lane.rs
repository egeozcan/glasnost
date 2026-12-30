//! Optional end-to-end checks with the Free Pack and the examples from
//! docs/game/mod-packages.md. No installed game data is needed.

use super::*;
use glasnost_convert::kinds::Kind as ArtKind;
use glasnost_net::start::StartInfo;
use glasnost_sim::rules::Kind;

fn path(var: &str) -> std::path::PathBuf {
    std::env::var_os(var)
        .expect("see docs/game/mod-packages.md")
        .into()
}

fn with_client(var: &'static str, check: impl FnOnce(Client) + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let mut c = Client::new();
            c.resize((960, 600));
            c.begin_job(Job::Folder(path(var)));
            finish(&mut c);
            assert!(c.offer_mod(), "{}", c.status);
            check(c);
        })
        .unwrap()
        .join()
        .unwrap();
}

fn art_ok(s: &Session) {
    for w in &s.loaded.map_warnings {
        assert!(!w.contains("glasnost-art"), "{w}");
    }
}

fn play(c: &mut Client, id: &str) -> String {
    start(c);
    let s = c.session.as_mut().unwrap();
    assert_eq!(s.map_id, id);
    art_ok(s);
    let g = &s.play.game;
    println!("seed 193 {id} start {}", g.state_hash());
    let index = g.world.rules().index_of(Kind::Vehicle, "LANTERN").unwrap();
    assert!(
        s.loaded
            .assets
            .modern
            .models
            .contains_key(&(ArtKind::Vehicles, index as usize))
    );
    let g = &mut s.play.game;
    assert_eq!(g.world.houses[0].credits, 14500);
    let computer = g.ai_houses()[0];
    let deployed = |g: &Game| {
        g.world
            .objects
            .values()
            .any(|o| o.on_map && o.owner == Some(computer) && o.kind == Kind::Building)
    };
    assert!(!deployed(g));
    for t in 1..=90 {
        g.step();
        if t == 16 {
            println!("seed 193 {id} tick {t} {}", g.state_hash());
        }
    }
    assert!(g.lua_faults().next().is_none());
    assert!(deployed(g), "Lookout should deploy the computer's builder");
    let end = g.state_hash();
    leave(c);
    end
}

#[test]
#[ignore = "uses the generated Free Pack and Signal Reach ZIP"]
fn signal_reach() {
    with_client("GLASNOST_FREE_PACK", |mut c| {
        enter(&mut c, ModChoice::File(path("GLASNOST_MOD_ZIP")));
        let id = content_hash(&c.active_mod().unwrap().maps[0].bytes);
        let hash = play(&mut c, &id);
        c.menu_press(MenuHit::Skirmish);
        assert_eq!(play(&mut c, &id), hash);
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::OpenMaps);
        press(&mut c, GenHit::Open);
        let preview = content_hash(&c.generation.draft.as_ref().unwrap().map.bytes);
        assert_ne!(id, preview);
        press(&mut c, GenHit::Use);
        play(&mut c, &preview);
    });
}

// spec: S-0412 claim 8 (teams), S-0409 (visibility), S-0214 claim 11 (orders).
#[test]
#[ignore = "uses the generated Free Pack and Signal Reach ZIP"]
fn lookout_patrols_when_only_an_ally_is_visible() {
    use glasnost_sim::{orders::Order, rules::Behaviour};

    with_client("GLASNOST_FREE_PACK", |mut c| {
        enter(&mut c, ModChoice::File(path("GLASNOST_MOD_ZIP")));
        let setup = c.shell.setup.as_mut().unwrap();
        setup.slots[0].team = Some(1);
        setup.slots[1].team = Some(1);
        setup.slots[2].kind = ui_setup::SlotKind::Ai;
        start(&mut c);
        let play = &mut c.session.as_mut().unwrap().play;
        let ally = play.me();
        let g = &mut play.game;
        let lookout = g.ai_houses()[0];
        let at = g
            .world
            .objects
            .values()
            .find(|o| o.owner == Some(ally) && o.on_map)
            .unwrap()
            .pos;
        glasnost_sim::econ::shroud::area_reveal(&mut g.world, lookout, at, 8);
        let mut patrolled = false;
        for _ in 0..90 {
            g.step_observing(|w| {
                patrolled |= w.houses[usize::from(lookout.0)].pending.iter().any(|o| {
                    matches!(
                        o,
                        Order::Behaviour {
                            behaviour: Behaviour::Move,
                            attack_move: true,
                            ..
                        }
                    )
                });
            });
        }
        assert!(g.lua_faults().next().is_none());
        assert!(
            patrolled,
            "Lookout should keep patrolling past friendly contacts"
        );
    });
}

struct Sample {
    start: StartInfo,
    hash: String,
    save: Vec<u8>,
    replay: Vec<u8>,
    pixels: Vec<u8>,
}

fn sample(c: &mut Client) -> Sample {
    let base_art = c.active_mod().is_none();
    c.menu_press(MenuHit::Skirmish);
    start(c);
    let s = c.session.as_mut().unwrap();
    art_ok(s);
    // Let the opening reveal around the local builder run and draw the
    // live objects before comparing battlefield pixels.
    for _ in 0..30 {
        s.step();
    }
    let pixels = s.map_rgba();
    let g = &s.play.game;
    let beetle = g.world.rules().index_of(Kind::Vehicle, "VCBEETLE").unwrap();
    assert_eq!(
        s.loaded
            .assets
            .modern
            .models
            .contains_key(&(ArtKind::Vehicles, beetle as usize)),
        base_art
    );
    let start = StartInfo::new(
        "mod check",
        &g.world.rules().hash,
        &s.map_id,
        &g.replay().setup,
        Default::default(),
    );
    let sample = Sample {
        start,
        hash: g.state_hash(),
        save: g.save(),
        replay: g.replay().to_bytes(),
        pixels,
    };
    leave(c);
    sample
}

#[test]
#[ignore = "uses the generated Free Pack with a local art pack"]
fn only_the_pixels_change_and_removing_the_package_restores_local_art() {
    with_client("GLASNOST_MODERN_PACK", |mut c| {
        let before = sample(&mut c);
        let mut art: serde_json::Value = serde_json::from_slice(include_bytes!(
            "../../examples/signal_reach/content/glasnost-art/pack.json"
        ))
        .unwrap();
        // Keep only the three Free Pack builders. No new rules needed.
        art["entries"].as_array_mut().unwrap().pop();
        c.select_mod(chosen(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Beacons","art":"glasnost-art/pack.json"}"#,
            ),
            ("glasnost-art/pack.json", art.to_string().as_bytes()),
            (
                "glasnost-art/beacon.obj",
                include_bytes!("../../examples/signal_reach/content/glasnost-art/beacon.obj"),
            ),
            (
                "glasnost-art/beacon.mtl",
                include_bytes!("../../examples/signal_reach/content/glasnost-art/beacon.mtl"),
            ),
        ]));
        finish(&mut c);
        assert!(c.active_mod().is_some(), "{}", c.status);
        let during = sample(&mut c);
        c.select_mod(ModChoice::Remove);
        finish(&mut c);
        assert!(c.active_mod().is_none());
        let after = sample(&mut c);
        assert!(before.pixels != during.pixels);
        assert!(before.pixels == after.pixels);
        for other in [&during, &after] {
            assert_eq!(before.start.mismatch(&other.start), None);
            assert_eq!(before.hash, other.hash);
            assert!(before.save == other.save);
            assert!(before.replay == other.replay);
        }
        // pincer.mtl exists in the installed art folder. A packaged
        // model referencing it must fall back, without using that copy.
        enter(
            &mut c,
            chosen(&[
                (
                    "mod.json",
                    br#"{"schema":1,"name":"Missing sidecar","art":"glasnost-art/pack.json"}"#,
                ),
                (
                    "glasnost-art/pack.json",
                    br#"{"version":1,"entries":[{"model":"MEFOUND","file":"beam.obj"}]}"#,
                ),
                (
                    "glasnost-art/beam.obj",
                    b"mtllib pincer.mtl\nv 0 0 0\nv 1 0 0\nv 0 1 0\nusemtl gold\nf 1 2 3\n",
                ),
            ]),
        );
        start(&mut c);
        assert!(
            c.session
                .as_ref()
                .unwrap()
                .loaded
                .assets
                .modern
                .models
                .is_empty()
        );
        leave(&mut c);
        let menu = c.frame().0.texts().join(" ");
        assert!(
            menu.contains("Missing sidecar") && menu.contains("skipped"),
            "{menu}"
        );

        // This model imports successfully. Its lack of visible pixels
        // only becomes apparent when the builder is drawn in the game.
        c.select_mod(ModChoice::Remove);
        finish(&mut c);
        c.select_mod(chosen(&[
            (
                "mod.json",
                br#"{"schema":1,"name":"Glass","art":"glasnost-art/pack.json"}"#,
            ),
            ("glasnost-art/pack.json", art.to_string().as_bytes()),
            (
                "glasnost-art/beacon.obj",
                b"mtllib zero.mtl\nusemtl glass\nv 0 0 0\nv 1 0 0\nv 0 0 1\nf 1 2 3\n",
            ),
            ("glasnost-art/zero.mtl", b"newmtl glass\nd 0\n"),
        ]));
        finish(&mut c);
        let glass = sample(&mut c);
        assert!(glass.pixels == before.pixels);
        let menu = c.frame().0.texts().join(" ");
        assert!(menu.contains("could not draw facing"), "{menu}");
    });
}

// spec: S-0412 (starting armies), S-0308 (weapons), S-0214 (orders).
#[test]
#[ignore = "uses the generated Free Pack"]
fn frost_and_ember() {
    with_client("GLASNOST_FREE_PACK", |mut c| {
        let download = include_bytes!("../../../../site/mods/Frost-and-Ember.zip");
        let package = ModPackage::parse(download).unwrap();
        let id = content_hash(&package.maps[0].bytes);
        enter(&mut c, ModChoice::Loaded(Arc::new(package)));
        assert_eq!(
            c.install.as_ref().unwrap().setup.countries,
            ["Frost", "Ember"]
        );
        for first in 0..2 {
            let slots = &mut c.shell.setup.as_mut().unwrap().slots;
            slots[0].country = Some(first);
            slots[1].country = Some(1 - first);
            start(&mut c);
            let session = c.session.as_mut().unwrap();
            assert_eq!(session.map_id, id);
            let g = &mut session.play.game;
            let world = &g.world;
            let mut counts = [0; 2];
            for o in world
                .objects
                .values()
                .filter(|o| o.on_map && o.kind == Kind::Vehicle)
            {
                let owner = usize::from(o.owner.unwrap().0);
                let army = (first + owner) % 2;
                let unit = &world.rules().vehicles[o.type_index as usize];
                assert_eq!(unit.name, ["Rime", "Kiln"][army]);
                assert_eq!(unit.primary.as_deref(), Some(["IceNeedle", "Flare"][army]));
                counts[owner] += 1;
            }
            assert_eq!(counts, [4, 4]);
            let cpu = g.ai_houses()[0];
            let positions = |g: &Game| {
                g.world
                    .objects
                    .values()
                    .filter(|o| o.on_map && o.owner == Some(cpu) && o.kind == Kind::Vehicle)
                    .map(|o| o.pos)
                    .collect::<Vec<_>>()
            };
            let before = positions(g);
            let matchup = ["Frost vs Ember", "Ember vs Frost"][first];
            println!("{matchup} seed 193 {id} start {}", g.state_hash());
            for t in 1..=90 {
                g.step();
                if t == 16 {
                    println!("{matchup} seed 193 {id} tick {t} {}", g.state_hash());
                }
            }
            assert!(g.lua_faults().next().is_none());
            assert_ne!(
                positions(g),
                before,
                "Charge should move the computer squad"
            );
            leave(&mut c);
            c.menu_press(MenuHit::Skirmish);
        }
    });
}

// spec: S-0302, S-0308, S-0412. Real fire in the eight-vehicle sample.
#[test]
#[ignore = "uses the generated Free Pack"]
fn second_wind() {
    use glasnost_sim::combat::{damage, effects::Effect};
    use glasnost_sim::gameplay::{live_unit, percent};
    use std::collections::BTreeMap;

    with_client("GLASNOST_FREE_PACK", |mut c| {
        let zip = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../site/mods/Second-Wind.zip");
        enter(&mut c, ModChoice::File(zip));
        let package = c.package.clone().unwrap();
        let id = content_hash(&package.maps[0].bytes);
        let countries = |c: &mut Client| {
            let slots = &mut c.shell.setup.as_mut().unwrap().slots;
            slots[0].country = Some(0);
            slots[1].country = Some(1);
        };
        countries(&mut c);
        start(&mut c);
        let s = c.session.as_mut().unwrap();
        assert_eq!(s.map_id, id);
        let g = &mut s.play.game;
        assert_eq!(g.gameplay_script_count(), 1);
        println!("Second Wind seed 193 {id} start {}", g.state_hash());
        for _ in 0..16 {
            g.step();
        }
        println!("Second Wind seed 193 {id} tick 16 {}", g.state_hash());
        assert_eq!(g.gameplay_faults().next(), None);
        leave(&mut c);

        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::Kind(0, 1));
        c.shell.setup.as_mut().unwrap().slots[0].ai.script = glasnost_ai::lua::ID;
        countries(&mut c);
        start(&mut c);
        let s = c.session.as_mut().unwrap();
        assert!(s.play.local.is_none());
        let g = &mut s.play.game;
        let mut activations = BTreeMap::new();
        let mut expired = false;
        let mut reloaded = false;
        for tick in 1..=6000 {
            if g.outcome().is_some() {
                break;
            }
            g.step();
            assert_eq!(g.gameplay_faults().next(), None);
            assert_eq!(g.lua_faults().next(), None);
            if tick == 1 {
                assert!(g.gameplay_notices()[0].starts_with("Second Wind"));
            }
            let w = &g.world;
            for o in w.objects.values().filter(|o| live_unit(w, o.id).is_some()) {
                let power = percent(o.combat.firepower_mult, w.rules().mode);
                if let Some(&start) = activations.get(&o.id) {
                    if tick / 15 * 15 >= start + 90 {
                        expired = true;
                        assert_eq!(power, 100, "boost expired and cannot retrigger");
                    } else {
                        assert_eq!(power, 150);
                    }
                } else if power == 150 {
                    let hp = w
                        .effects
                        .iter()
                        .rev()
                        .find_map(|e| match e {
                            Effect::Hit { id, health, .. } if *id == o.id => Some(health.1),
                            _ => None,
                        })
                        .expect("triggered by a hit this tick");
                    let max = damage::strength(w, o.id);
                    assert!(hp * 2 < max);
                    assert_eq!(o.health, hp + max / 4);
                    assert!(g.gameplay_notices()[0].contains("+50%"));
                    activations.insert(o.id, tick);
                }
            }
            g.world.effects.clear();
            if !reloaded && !activations.is_empty() {
                let (save, hash) = g.save_and_state_hash();
                **g = Game::load_with_scripts(
                    &save,
                    g.world.rules_arc(),
                    g.world.catalogue.clone().unwrap(),
                    package.ai.as_ref(),
                    &package.scripts,
                )
                .unwrap();
                assert_eq!(g.state_hash(), hash);
                reloaded = true;
            }
        }
        println!(
            "Second Wind Watch activations {activations:?}, expired {expired}, ticks {}",
            g.replay().ticks
        );
        assert!(reloaded && activations.len() >= 2 && expired);
        assert!(g.outcome().is_some());
        let replay = g.replay().clone();
        let hash = g.state_hash();
        let rules = g.world.rules_arc();
        let catalogue = g.world.catalogue.clone().unwrap();
        let rerun = Game::run_replay_with_scripts(
            &replay,
            rules,
            &s.loaded.map,
            catalogue,
            package.ai.as_ref(),
            &package.scripts,
            |_| {},
        )
        .unwrap();
        assert_eq!(
            rerun.state_hash(),
            hash,
            "uninterrupted replay of the Watch match"
        );
        leave(&mut c);
        c.select_mod(ModChoice::Remove);
        finish(&mut c);
        assert!(c.active_mod().is_none());
        c.menu_press(MenuHit::Skirmish);
        start(&mut c);
        assert_eq!(
            c.session
                .as_ref()
                .unwrap()
                .play
                .game
                .gameplay_script_count(),
            0
        );
    });
}

// spec: S-0308, S-0412. Ordered ZIPs use the same weapon registry and
// starting armies as one manifest. Also emit real native rules and game
// hashes for the browser checks, independent of network lobby entropy.
#[test]
#[ignore = "uses the generated Free Pack and the two forms of Second Wind"]
fn ordered_mods() {
    use glasnost_net::lobby::content::Offer;

    with_client("GLASNOST_FREE_PACK", |mut c| {
        let read = |names: &[&str]| {
            let paths = names
                .iter()
                .map(|name| {
                    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                        .join("../../site/mods")
                        .join(name)
                        .to_str()
                        .unwrap()
                        .to_owned()
                })
                .collect::<Vec<_>>();
            ModLibrary::read_files(&paths).unwrap()
        };
        let single = read(&["Second-Wind.zip"]);
        let mut pair = read(&["Frost-and-Ember.zip", "Second-Wind-Ability.zip"]);
        let offer = |list: &ModLibrary| {
            Offer::new(list.active().map(|p| p.info()).collect(), None)
                .unwrap()
                .id
        };
        assert_ne!(offer(&single), offer(&pair));
        let game = |c: &mut Client, list: ModLibrary, damage| {
            c.open_mod_manager(list);
            c.apply_mods();
            finish(c);
            assert!(c.idle_menu(), "{}", c.status);
            c.menu_press(MenuHit::Skirmish);
            let slots = &mut c.shell.setup.as_mut().unwrap().slots;
            slots[0].country = Some(0);
            slots[1].country = Some(1);
            start(c);
            let s = c.session.as_mut().unwrap();
            let id = &s.map_id;
            let g = &mut s.play.game;
            assert_eq!(g.world.rules().weapons["IceNeedle"].damage, Some(damage));
            assert_eq!(g.gameplay_script_count(), 1);
            let hash = g.world.rules().hash.clone();
            let opening = g.state_hash();
            for _ in 0..16 {
                g.step();
            }
            let running = g.state_hash();
            println!("damage {damage} rules {hash}");
            println!("damage {damage} seed 193 {id} start {opening}");
            println!("damage {damage} seed 193 {id} tick 16 {running}");
            leave(c);
            (hash, opening, running)
        };
        assert_eq!(game(&mut c, single, 55), game(&mut c, pair.clone(), 55));
        for n in [57, 61] {
            let manifest = json!({"schema":1,"name":format!("Needle {n}"),"rules":["patch.jsonc"]});
            // Vary health too. Damage alone has no effect on a state hash until combat.
            let patch = json!({"schema":1,"mode":"patch","sim":{
                "weapons":{"IceNeedle":{"damage":n}}, "vehicles":{"Rime":{"strength":n*5}}
            }});
            let files = zip(&[
                ("mod.json", manifest.to_string().as_bytes()),
                ("patch.jsonc", patch.to_string().as_bytes()),
            ]);
            pair.add(Arc::new(ModPackage::parse(&files).unwrap()))
                .unwrap();
        }
        let first = game(&mut c, pair.clone(), 61);
        pair.entries.swap(2, 3);
        let reversed = game(&mut c, pair, 57);
        assert_ne!(first.0, reversed.0);
        assert_ne!(first.1, reversed.1);
        assert_ne!(first.2, reversed.2);
    });
}

// spec: S-0308, S-0312. Compare the first vehicle loss in real combat,
// including the tick after removal when only the effect has its position.
#[test]
#[ignore = "uses the generated Free Pack"]
fn comic_boom() {
    use glasnost_render::{projection::project_lifted, scene::Group};
    use glasnost_sim::combat::effects::Effect;

    fn duel(c: &mut Client, enabled: bool) -> String {
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::Kind(0, 1));
        let slots = &mut c.shell.setup.as_mut().unwrap().slots;
        slots[0].ai.script = glasnost_ai::lua::ID;
        slots[0].country = Some(0);
        slots[1].country = Some(1);
        start(c);
        let s = c.session.as_mut().unwrap();
        let mut loss = None;
        for _ in 0..600 {
            s.step();
            let bursts: Vec<_> = s
                .scene()
                .items
                .iter()
                .filter(|i| i.group == Group::Effects && s.scene().is_rgba(i.image))
                .map(|i| (i.x + 88, i.y + 86))
                .collect();
            let next = s.play.effects.iter().find_map(|e| match e {
                Effect::Killed {
                    live_kind: Some(Kind::Vehicle),
                    pos,
                    ..
                } => Some(project_lifted(pos.x, pos.y, pos.z)),
                _ => None,
            });
            let point = loss.or(next);
            assert_eq!(bursts, point.filter(|_| enabled).as_slice());
            if loss.is_some() {
                let hash = s.play.game.state_hash();
                leave(c);
                return hash;
            }
            loss = next;
        }
        panic!("no vehicle destroyed in the duel");
    }

    with_client("GLASNOST_FREE_PACK", |mut c| {
        let zip = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../site/mods/Frost-and-Ember.zip");
        enter(&mut c, ModChoice::File(zip));
        c.setup_press(SetupHit::Back);
        let original = duel(&mut c, false);
        open_manager(&mut c);
        click(&mut c, Action::AddBundled);
        finish(&mut c);
        click(&mut c, Action::Apply);
        finish(&mut c);
        assert_eq!(duel(&mut c, true), original);
    });
}

#[test]
#[ignore = "uses the generated Free Pack and Field Command ZIP"]
fn field_command() {
    use glasnost_sim::{
        econ::{TypeRef, production},
        orders::Order,
        rules::Behaviour,
        upgrades::{self, Effect},
        world::Target,
    };
    use glasnost_ui::{hud::HudHit, upgrades::Action};

    with_client("GLASNOST_FREE_PACK", |mut c| {
        let zip = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../site/mods/Field-Command.zip");
        enter(&mut c, ModChoice::File(zip));
        let lobby = c.shell.setup.as_mut().unwrap();
        lobby.units = 10;
        lobby.slots[0].country = Some(1);
        lobby.slots[1].country = Some(0);
        start(&mut c);
        let s = c.session.as_mut().unwrap();
        let me = s.play.me();
        let g = &mut s.play.game;
        let enemy = g.ai_houses()[0];
        let account = |g: &Game, h| upgrades::account(&g.world, h).unwrap().clone();
        assert_eq!(account(g, me).xp, 0);
        for _ in 0..5 {
            g.step();
        }
        let goal = g
            .world
            .objects
            .values()
            .find(|o| o.owner == Some(enemy) && o.on_map)
            .unwrap()
            .pos
            .cell();
        let fighters: Vec<_> = g
            .world
            .objects
            .values()
            .filter(|o| {
                o.owner == Some(me)
                    && o.on_map
                    && g.world
                        .rules()
                        .unit(o.kind, o.type_index)
                        .is_some_and(|u| u.armed())
            })
            .map(|o| o.id)
            .collect();
        println!(
            "Field Command seed 193 {} start {} fighters {fighters:?} goal {goal:?}",
            s.map_id,
            g.state_hash()
        );
        assert!(!fighters.is_empty());
        for &actor in &fighters {
            assert!(g.issue(
                me,
                Order::Behaviour {
                    actor,
                    behaviour: Behaviour::Move,
                    attack_move: true,
                    target: None,
                    dest: Some(Target::Cell(goal)),
                }
            ));
        }
        let mut focus = None;
        for _ in 0..3000 {
            if g.outcome().is_some() {
                break;
            }
            // Concentrate fire on one visible enemy mobile unit at a time.
            if focus.is_none_or(|id| g.world.obj(id).is_none_or(|o| !o.on_map || o.health <= 0))
                && let Some(target) = g
                    .world
                    .objects
                    .values()
                    .filter(|o| {
                        o.owner == Some(enemy)
                            && o.kind.is_mobile()
                            && o.on_map
                            && o.health > 0
                            && glasnost_ai::in_view(&g.world, me, o.id)
                    })
                    .min_by_key(|o| o.health)
                    .map(|o| o.id)
            {
                focus = Some(target);
                for &actor in &fighters {
                    g.issue(
                        me,
                        Order::Behaviour {
                            actor,
                            behaviour: Behaviour::Attack,
                            attack_move: false,
                            target: Some(Target::Object(target)),
                            dest: None,
                        },
                    );
                }
            }
            g.step();
            g.world.effects.clear();
            if upgrades::can_buy(&g.world, me, Effect::InfantryDiscount)
                && account(g, enemy).owns(Effect::TankSpeed)
            {
                break;
            }
        }
        let before = account(g, me).xp;
        assert!(before >= 20 && account(g, enemy).owns(Effect::TankSpeed));
        let troop = (0..g.world.rules().infantry.len())
            .map(|i| TypeRef {
                kind: Kind::Infantry,
                index: i as u32,
            })
            .find(|&t| production::price(&g.world, me, t) >= 10)
            .unwrap();
        let price = production::price(&g.world, me, troop);
        for action in [Action::Toggle, Action::Buy(Effect::InfantryDiscount)] {
            let _ = c.frame();
            let rect = c
                .session
                .as_ref()
                .unwrap()
                .hud_targets()
                .rect_of(&HudHit::Upgrade(action))
                .unwrap();
            access_tests::click(&mut c, rect);
        }
        // Save with the UI order pending. Both writers and the replay
        // must agree after it applies, including the AI's own purchase.
        let s = c.session.as_mut().unwrap();
        let g = &mut s.play.game;
        let (save, hash) = g.save_and_state_hash();
        assert!(save == g.save());
        assert_eq!(hash, g.state_hash());
        **g = Game::load(
            &save,
            g.world.rules_arc(),
            g.world.catalogue.clone().unwrap(),
        )
        .unwrap();
        assert_eq!(g.state_hash(), hash);
        g.step();
        assert!(account(g, me).owns(Effect::InfantryDiscount));
        assert_eq!(account(g, me).xp, before - 20);
        assert_eq!(production::price(&g.world, me, troop), price * 90 / 100);
        println!(
            "Field Command tick {}, human {:?}, AI {:?}",
            g.world.tick,
            account(g, me),
            account(g, enemy)
        );
        let replay = g.replay().clone();
        assert_eq!(
            replay
                .orders
                .iter()
                .filter(|(_, _, o)| matches!(o, Order::BuyUpgrade(_)))
                .count(),
            1
        );
        let rules = g.world.rules_arc();
        let catalogue = g.world.catalogue.clone().unwrap();
        let hash = g.state_hash();
        let rerun = Game::run_replay(&replay, rules, &s.loaded.map, catalogue, |_| {}).unwrap();
        assert_eq!(rerun.state_hash(), hash);
        leave(&mut c);
        c.menu_press(MenuHit::Skirmish);
        start(&mut c);
        assert_eq!(account(&c.session.as_ref().unwrap().play.game, me).xp, 0);
    });
}
