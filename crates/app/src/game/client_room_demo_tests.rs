//! Opt-in tests against the downloadable demos and a generated Free Pack.
//! See docs/game/mod-packages.md. These use normal network orders and loaders.
use super::*;
use glasnost_sim::gameplay::{live_unit, percent};

fn player(relay: &Relay, name: &str, demo: Option<&str>) -> Client {
    let mut c = Client::new();
    c.direct = None;
    c.cpu_map = false;
    c.resize((960, 600));
    let folder = std::env::var_os("GLASNOST_FREE_PACK").expect("path to the generated Free Pack");
    c.begin_job(Job::Folder(folder.into()));
    finish(&mut c);
    assert!(c.offer_mod(), "{}", c.status);
    if let Some(zip) = demo {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../site/mods")
            .join(zip);
        c.select_mod(ModChoice::File(path));
        finish(&mut c);
        assert!(c.active_mod().is_some(), "{}", c.status);
    }
    c.netform.relay = format!("ws://{}/", relay.addr);
    c.netform.name = name.into();
    c
}

fn with_relay(check: impl FnOnce(&Relay, &Clock) + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(16 * 1024 * 1024)
        .spawn(move || {
            let (_rt, relay) = relay(193);
            let clock = Clock::new();
            check(&relay, &clock);
        })
        .unwrap()
        .join()
        .unwrap();
}

fn play(demo: &'static str, check: fn(&Relay, &Clock, Client, Client)) {
    with_relay(move |relay, clock| {
        let host = player(relay, "Ann", Some(demo));
        let guest = player(relay, "Bea", None);
        check(relay, clock, host, guest);
    });
}

#[test]
#[ignore = "uses the generated Free Pack"]
fn signal_reach_maps_models_and_lua_opponent() {
    play("Signal-Reach.zip", |_, clock, mut a, mut b| {
        let packaged = content_hash(&a.active_mod().unwrap().maps[0].bytes);
        let generated = generate(&mut a);
        host(&mut a, clock, true);
        ask(&mut a, &mut b, clock);
        accept(&mut a, &mut b, clock);
        for (dir, hash) in [(-1, &packaged), (1, &generated)] {
            a.room_press(SetupHit::Map(dir));
            pump(clock, &mut [&mut a, &mut b], "selected map", |c| {
                c.iter().all(|p| &p.room().unwrap().map.hash == hash)
            });
        }
        a.room_press(SetupHit::Kind(2, -1));
        pump(clock, &mut [&mut a, &mut b], "computer", |c| {
            c[0].room().unwrap().setup.slots[2].kind == SlotKind::Ai
        });
        a.room_press(SetupHit::Script(2, -1));
        pump(clock, &mut [&mut a, &mut b], "Lua", |c| {
            c[1].room().unwrap().setup.slots[2].ai.script == glasnost_ai::lua::ID
        });
        begin(&mut a, &mut b, clock);
        agree(&mut a, &mut b, clock, 85);
        for c in [&a, &b] {
            let s = c.session.as_ref().unwrap();
            assert_eq!(s.map_id, generated);
            let g = &s.play.game;
            let index = g.world.rules().index_of(Kind::Vehicle, "LANTERN").unwrap();
            assert!(
                s.loaded
                    .assets
                    .modern
                    .models
                    .contains_key(&(glasnost_convert::kinds::Kind::Vehicles, index as usize))
            );
            assert!(
                !s.loaded
                    .map_warnings
                    .iter()
                    .any(|w| w.contains("glasnost-art"))
            );
            let ai = g.ai_houses()[0];
            assert!(
                g.world
                    .objects
                    .values()
                    .any(|o| o.on_map && o.owner == Some(ai) && o.kind == Kind::Building),
                "the Lookout strategy should deploy its builder"
            );
        }
    });
}

fn duel(a: &mut Client, b: &mut Client, clock: &Clock) {
    let hash = content_hash(&a.active_mod().unwrap().maps[0].bytes);
    host(a, clock, false);
    ask(a, b, clock);
    accept(a, b, clock);
    a.room_press(SetupHit::Country(0, 1));
    b.room_press(SetupHit::Country(1, -1));
    pump(clock, &mut [a, b], "Frost and Ember", |c| {
        c.iter().all(|c| {
            let rows = &c.room().unwrap().setup.slots;
            rows[0].country == Some(0) && rows[1].country == Some(1)
        })
    });
    begin(a, b, clock);
    for p in [&*a, &*b] {
        let s = p.session.as_ref().unwrap();
        assert_eq!(s.map_id, hash);
        let w = &s.play.game.world;
        let mut counts = BTreeMap::new();
        for o in w
            .objects
            .values()
            .filter(|o| o.on_map && o.kind == Kind::Vehicle)
        {
            let unit = &w.rules().vehicles[o.type_index as usize];
            *counts.entry(unit.name.as_str()).or_insert(0) += 1;
        }
        assert_eq!(counts, BTreeMap::from([("Rime", 4), ("Kiln", 4)]));
    }
    agree(a, b, clock, 15);
}

#[test]
#[ignore = "uses the generated Free Pack"]
fn frost_and_ember_both_armies_on_narrows() {
    play("Frost-and-Ember.zip", |_, clock, mut a, mut b| {
        duel(&mut a, &mut b, clock)
    });
}

// spec: S-0213, S-0214. Send both armies toward one another through each
// person's order outbox. The simulation decides the targets and damage.
fn charge(c: &mut Client) {
    let s = c.session.as_mut().unwrap();
    let w = &s.play.game.world;
    let me = s.play.me();
    let mut units = w
        .objects
        .values()
        .filter(|o| o.on_map && o.kind == Kind::Vehicle);
    let cell = units
        .clone()
        .find(|o| o.owner != Some(me))
        .unwrap()
        .pos
        .cell();
    let orders = units
        .by_ref()
        .filter(|o| o.owner == Some(me))
        .map(|o| Order::Behaviour {
            actor: o.id,
            behaviour: Behaviour::Move,
            attack_move: true,
            target: None,
            dest: Some(Target::Cell(cell)),
        })
        .collect();
    assert_eq!(s.play.issue(orders), 4);
}

#[test]
#[ignore = "uses the generated Free Pack"]
fn second_wind_combat_and_reconnect() {
    play("Second-Wind.zip", |relay, clock, mut a, mut b| {
        duel(&mut a, &mut b, clock);
        let mut returning = player(relay, "Bea", None);
        charge(&mut a);
        charge(&mut b);
        // An update can run several ticks on a busy machine. Compare a
        // common boosted tick and the on-screen notice on both clients.
        let mut hits = [BTreeMap::new(), BTreeMap::new()];
        let deadline = Instant::now() + Duration::from_secs(120);
        let (tick, hash) = 'combat: loop {
            for (k, c) in [&mut a, &mut b].into_iter().enumerate() {
                c.update(clock.now());
                let play = &c.session.as_ref().expect("game still running").play;
                let g = &play.game;
                let w = &g.world;
                assert_eq!(g.gameplay_script_count(), 1);
                assert!(g.gameplay_faults().next().is_none());
                assert!(c.net_desync().is_none());
                if !hits[k].contains_key(&w.tick)
                    && w.objects.values().any(|o| {
                        live_unit(w, o.id).is_some()
                            && percent(o.combat.firepower_mult, w.rules().mode) == 150
                    })
                {
                    assert!(play.messages.iter().any(|m| m.text().contains("+50%")));
                    let hash = g.state_hash();
                    if let Some(other) = hits[1 - k].get(&w.tick) {
                        assert_eq!(&hash, other, "Second Wind at tick {}", w.tick);
                        break 'combat (w.tick, hash);
                    }
                    hits[k].insert(w.tick, hash);
                }
                assert!(
                    Instant::now() < deadline,
                    "no Second Wind boost by tick {}",
                    w.tick
                );
            }
            std::thread::sleep(Duration::from_millis(1));
        };
        println!("Second Wind boost on both clients at tick {tick} with hash {hash}");
        returning.settings.rejoin = b.settings.rejoin.clone();
        drop(b);
        pump(clock, &mut [&mut a], "disconnect", |c| {
            notice(c[0], |t| t.starts_with("Bea left the game"))
        });
        press_menu(&mut returning, MenuHit::Multiplayer);
        press_net(&mut returning, NetHit::Reconnect);
        pump(
            clock,
            &mut [&mut a, &mut returning],
            "scripted rejoin",
            |c| {
                assert!(c[1].networked(), "{:?}", c[1].net_status);
                notice(c[1], |t| t == "You are back in the game.")
            },
        );
        let after = tick_of(&a) + 10;
        agree(&mut a, &mut returning, clock, after);
        assert_eq!(
            returning
                .session
                .as_ref()
                .unwrap()
                .play
                .game
                .gameplay_script_count(),
            1
        );
        assert!(returning.active_mod().is_none());
    });
}

/// A desktop host and a real browser join over a loopback WebSocket. Use a
/// stored ZIP near the size limit to exercise flow control on both platforms.
#[test]
#[ignore = "uses cargo xtask site and web-tests Playwright Chromium"]
fn mixed_room_large_zip() {
    use std::io::{Cursor, Write};
    use std::process::Command;

    with_relay(|relay, clock| {
        let mut a = player(relay, "Ann", None);
        let z = include_bytes!("../../../../site/mods/Frost-and-Ember.zip");
        let mut writer = zip::ZipWriter::new_append(Cursor::new(z.to_vec())).unwrap();
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Stored);
        let data = vec![3; 15 * 1024 * 1024];
        for i in 0..4 {
            writer
                .start_file(format!("extra-{i}.bin"), options)
                .unwrap();
            writer.write_all(&data).unwrap();
        }
        let bytes = writer.finish().unwrap().into_inner();
        let add_on = include_bytes!("../../../../site/mods/Second-Wind-Ability.zip");
        let mut list = ModLibrary::single(Arc::new(ModPackage::parse(&bytes).unwrap()));
        list.add(Arc::new(ModPackage::parse(add_on).unwrap()))
            .unwrap();
        drop(bytes);
        a.open_mod_manager(list);
        a.apply_mods();
        finish(&mut a);
        host(&mut a, clock, false);
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut web = Command::new("node")
            .current_dir(root)
            .args(["web-tests/browser-rooms.mjs", "--relay-guest"])
            .arg(relay.addr.port().to_string())
            .arg(a.room_code().unwrap())
            .spawn()
            .unwrap();
        let deadline = Instant::now() + Duration::from_secs(300);
        let mut started = false;
        loop {
            if let Some(result) = web.try_wait().unwrap() {
                assert!(result.success(), "browser guest failed");
                break;
            }
            if Instant::now() >= deadline {
                let _ = web.kill();
                let _ = web.wait();
                panic!("browser timed out");
            }
            a.update(clock.now());
            run_start(&mut a);
            if !started
                && a.room().is_some_and(|r| {
                    r.members.len() == 2 && r.members.iter().all(|m| m.id == r.host || m.ready)
                })
            {
                press_room(&mut a, SetupHit::Start_);
                started = true;
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        assert!(a.net_desync().is_none());
        assert!(a.lockstep().unwrap().agreed() >= 2);
        assert_eq!(
            a.session
                .as_ref()
                .unwrap()
                .play
                .game
                .gameplay_script_count(),
            1
        );
    });
}
