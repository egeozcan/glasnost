//! Real relays and fresh installs. Shut the whole first relay down before
//! anyone opens the file. The only persisted state is the chosen save.

use super::*;
use crate::game::{
    client::records::tests::{export, hit, on_stack, panel, read, screen},
    recording::MatchFile,
};
use bytes::Bytes;
use glasnost_net::lobby::content::OptionSource;
use glasnost_sim::mod_options::Value;
use glasnost_ui::records::Hit;

fn save_modded_room() -> Bytes {
    let (_rt, relay) = relay(170);
    let clock = Clock::new();
    let mut a = player(&relay, "Ann", Some(&water(true)));
    // A companion v2 program reads the first ZIP's non-default value.
    add_tide(&mut a, b"if not game.options.tide then missing_tide() end memory.decisions = (memory.decisions or 0) + 1");
    a.menu_press(MenuHit::Skirmish);
    press_room(&mut a, SetupHit::ModOptions);
    press_room(&mut a, SetupHit::OptionEdit(0, 1));
    press_room(&mut a, SetupHit::OptionsDone);
    a.setup_press(SetupHit::Back);
    let mut b = player(&relay, "Bea", None);
    generate(&mut a);
    host(&mut a, &clock, true);
    ask(&mut a, &mut b, &clock);
    accept(&mut a, &mut b, &clock);
    a.room_press(SetupHit::Kind(2, -1));
    pump(&clock, &mut [&mut a, &mut b], "computer", |c| {
        c.iter()
            .all(|p| p.room().unwrap().setup.slots[2].kind == SlotKind::Ai)
    });
    a.room_press(SetupHit::Script(2, -1));
    pump(&clock, &mut [&mut a, &mut b], "Lua", |c| {
        c.iter()
            .all(|p| p.room().unwrap().setup.slots[2].ai.script == glasnost_ai::lua::ID)
    });
    begin(&mut a, &mut b, &clock);
    agree(&mut a, &mut b, &clock, 48);
    a.session
        .as_mut()
        .unwrap()
        .play
        .issue(vec![Order::GameSpeed { speed: 2 }]);
    b.session.as_mut().unwrap().play.cheer();
    agree(&mut a, &mut b, &clock, 80);
    // Save from the guest. The content came from the other player.
    assert!(b.active_mod().is_none());
    panel(&mut b);
    hit(&mut b, Hit::Include);
    let bytes = export(&mut b, Hit::Save);
    let file = MatchFile::decode(bytes.clone()).unwrap();
    assert_eq!(file.core.speed, 2);
    assert_eq!(file.core.mods.len(), 2);
    assert!(file.layout.is_some());
    let roster = file.core.roster.as_ref().unwrap();
    assert!(roster.shared_scripts);
    assert_eq!(roster.option_source, Some(OptionSource::Shared));
    assert!(roster.setup.option_layout_selected);
    assert_eq!(
        file.core.journal.mod_options.as_slice()[0].value,
        Value::Bool(true)
    );
    assert!(!file.core.journal.orders.is_empty());
    assert_eq!(
        file.core.hash,
        b.session.as_ref().unwrap().play.game.state_hash()
    );
    let code = b.room_code().unwrap();
    assert!(!bytes.windows(code.len()).any(|w| w == code.as_bytes()));
    bytes
}

fn from_disk(c: &mut Client, clock: &Clock, bytes: Bytes) {
    press_menu(c, MenuHit::Multiplayer);
    press_net(c, NetHit::OpenSave);
    read(c, bytes);
    hit(c, Hit::Host);
    assert!(c.files.host.is_some());
    assert_eq!(c.shell.screen, Screen::Multiplayer);
    let _ = c.frame();
    assert!(c.net_targets.rect_of(&NetHit::Join).is_none());
    press_net(c, NetHit::Host);
    assert!(!c.networked());
    screen(c, "host-saved");
    assert!(c.net_targets.rect_of(&NetHit::Private).is_none());
    let layout = c.files.host.as_ref().unwrap().shared.offer.layout.is_some();
    press_net(c, NetHit::Share { layout });
    pump(clock, &mut [c], "saved room", |c| {
        assert!(c[0].networked(), "{:?}", c[0].net_status());
        c[0].room_code().is_some()
    });
}

/// Stress the host transition independently of relay latency. The extra
/// commands are a synthetic load, not a typical player's input rate.
#[test]
#[ignore = "release performance probe for hosting a long journal"]
fn prepare_a_large_saved_room_on_the_desktop_loader() {
    use crate::game::{
        client::{Key, access_tests::key, records::tests::settle},
        recording::{Kind, View},
    };
    use glasnost_sim::world::HouseId;
    use std::time::{Duration, Instant};
    on_stack(|| {
        let save = save_modded_room();
        let (_rt, relay) = relay(179);
        let mut c = player(&relay, "Previous", None);
        panel(&mut c);
        read(&mut c, save);
        hit(&mut c, Hit::Watch);
        key(&mut c, Key::PageDown);
        settle(&mut c);
        // Advance the original network simulation offline. This preserves
        // real scripts and the exact opening without waiting out a match.
        let s = c.session.as_mut().unwrap();
        let g = &mut s.play.game;
        for _ in 0..2000 {
            for _ in 0..100 {
                assert!(g.issue(HouseId(0), Order::Cheer));
            }
            g.step();
            g.world.effects.clear();
            s.play.capture.after_tick(g);
        }
        let file = MatchFile::capture(
            g,
            &s.play.capture,
            c.files.active.as_ref().unwrap(),
            Kind::Save,
            View::clock_only(s.play.clock_units),
            g.world.game_speed,
        );
        let bytes: Bytes = file.encode(true, false).unwrap().into();
        println!(
            "{} orders, {} ticks, {} bytes in the original save",
            file.core.journal.orders.len(),
            file.core.journal.ticks,
            bytes.len()
        );
        drop(c);
        let mut c = player(&relay, "Next", None);
        panel(&mut c);
        read(&mut c, bytes);
        let _ = c.frame();
        key(&mut c, Key::Tab);
        let (mut loader, rx) = crate::game::native_jobs::tests::loader();
        let start = Instant::now();
        key(&mut c, Key::Enter);
        for stage in ["restore game", "prepare shared files"] {
            assert!(c.job.is_some());
            let sent = Instant::now();
            loader.dispatch(&mut c);
            let result = rx.recv_timeout(Duration::from_secs(30)).unwrap();
            let ready = Instant::now();
            loader.finish(&mut c, result);
            println!(
                "{stage} took {:.2?} including dispatch, main thread completion {:.2?}",
                ready - sent,
                ready.elapsed()
            );
        }
        let resume = c
            .files
            .host
            .as_ref()
            .expect("prepared room")
            .shared
            .offer
            .resume
            .as_ref()
            .unwrap();
        assert_eq!(
            resume.state,
            glasnost_net::sim::hash_from_hex(&file.core.hash).unwrap()
        );
        assert_eq!(resume.tick, file.core.journal.ticks as u32);
        println!(
            "ready to host in {:.2?}, {} saved bytes to transfer",
            start.elapsed(),
            resume.file.len
        );
    });
}

#[test]
fn cancel_after_preparing_the_room_payload_keeps_the_file_open_for_retry() {
    use crate::game::client::{Key, access_tests::key, run_job};
    on_stack(|| {
        let save = save_modded_room();
        let (_rt, relay) = relay(178);
        let mut c = player(&relay, "Return", None);
        panel(&mut c);
        read(&mut c, save);
        let _ = c.frame();
        key(&mut c, Key::Tab);
        key(&mut c, Key::Enter);
        // The first job resolves files and restores the game.
        let opened = pollster::block_on(Box::pin(run_job(c.job.take().unwrap())));
        c.done(opened);
        assert!(
            c.files.host.is_none() && c.job.is_some(),
            "room preparation must run on the loader"
        );
        // Compression and manifest hashing have finished on the worker
        // just as the player cancels. Its reply is now stale.
        let prepared = pollster::block_on(Box::pin(run_job(c.job.take().unwrap())));
        key(&mut c, Key::Escape);
        c.done(prepared);
        assert!(c.files.host.is_none() && c.session.is_none());
        hit(&mut c, Hit::Host);
        assert!(c.files.host.is_some());
        assert_eq!(c.shell.screen, Screen::Multiplayer);
    });
}

#[test]
fn resume_after_shutdown_with_replacement_swap_recold_rejoin_and_idle_rehost() {
    on_stack(|| {
        let bytes = save_modded_room();
        let file = MatchFile::decode(bytes.clone()).unwrap();
        let tick = file.core.journal.ticks;
        let (_rt, relay) = relay(171);
        let clock = Clock::new();
        let mut a = player(&relay, "Bea", None);
        from_disk(&mut a, &clock, bytes.clone());
        assert_eq!(a.room().unwrap().members[0].row, 1);
        assert!(a.active_mod().is_none());
        screen(&mut a, "saved-lobby");
        press_room(&mut a, SetupHit::ModOptions);
        let _ = a.frame();
        assert!(
            a.setup_targets
                .rect_of(&SetupHit::OptionEdit(0, 1))
                .is_none()
        );
        press_room(&mut a, SetupHit::OptionsDone);
        assert!(a.settings.rejoin.is_none());
        let mut b = player(&relay, "Cy", None);
        ask(&mut a, &mut b, &clock);
        screen(&mut b, "saved-offer");
        accept(&mut a, &mut b, &clock);
        press_room(&mut a, SetupHit::Assign(1));
        press_room(&mut a, SetupHit::Seat(1, 0));
        // Let the relay finish the swap before Cy hears of it. His Ready
        // click is still for the old army, even though the map is unchanged.
        pump(&clock, &mut [&mut a], "host sees swap", |c| {
            c[0].room().unwrap().members[0].name == "Bea"
        });
        assert_eq!(b.room().unwrap().members[0].name, "Cy");
        press_room(&mut b, SetupHit::Start_);
        pump(&clock, &mut [&mut a, &mut b], "stale Ready answered", |c| {
            let guest = &c[1];
            guest.net.as_ref().unwrap().note.is_some()
                || guest.room().unwrap().members.iter().any(|m| m.ready)
        });
        assert_eq!(b.room().unwrap().members[0].name, "Bea");
        assert!(!b.room().unwrap().members.iter().any(|m| m.ready));
        assert!(
            b.net
                .as_ref()
                .unwrap()
                .note
                .as_ref()
                .unwrap()
                .0
                .contains("seats changed")
        );
        check_host_start(&mut a, false);
        screen(&mut b, "saved-ready-again");
        screen(&mut a, "saved-swap");
        // Hold the Not ready button while the host exchanges our army.
        // On the next frame the same button means Ready for the new army.
        for (finger, from, to, ack) in [(false, 0, 1, "mouse up"), (true, 1, 0, "finger up")] {
            // A change in readiness alone must leave the host's swap
            // under the pointer. Neither army changed hands yet.
            press_room(&mut a, SetupHit::Assign(from));
            let _ = a.frame();
            let swap = SetupHit::Seat(from, to);
            let point = a.setup_targets.rect_of(&swap).unwrap().centre();
            a.pointer_down(Button::Left, point);
            press_room(&mut b, SetupHit::Start_);
            pump(&clock, &mut [&mut a, &mut b], "ready before swap", |c| {
                c.iter().all(|p| {
                    p.room()
                        .unwrap()
                        .members
                        .iter()
                        .any(|m| m.name == "Cy" && m.ready)
                })
            });
            let _ = b.frame();
            let button = b.setup_targets.rect_of(&SetupHit::Start_).unwrap().centre();
            if finger {
                b.touch(
                    touch::Phase::Start,
                    7,
                    button,
                    clock.now(),
                    Modifiers::default(),
                );
            } else {
                b.pointer_down(Button::Left, button);
            }
            let _ = a.frame();
            screen(&mut a, "saved-swap-held");
            assert_eq!(a.setup_targets.hit(point), Some(swap));
            a.pointer_up(Button::Left, point, Modifiers::default());
            pump(&clock, &mut [&mut a, &mut b], "swap during press", |c| {
                c.iter()
                    .all(|p| p.room().unwrap().members[to].name == "Bea")
            });
            let _ = b.frame();
            assert_eq!(b.setup_targets.hit(button), Some(SetupHit::Start_));
            if finger {
                b.touch(
                    touch::Phase::End,
                    7,
                    button,
                    clock.now(),
                    Modifiers::default(),
                );
            } else {
                b.pointer_up(Button::Left, button, Modifiers::default());
            }
            // A later message on the same connection proves the relay
            // has processed any readiness change sent upon release.
            b.say(ack);
            pump(&clock, &mut [&mut a, &mut b], "release delivered", |c| {
                c.iter()
                    .all(|p| p.chat_lines().iter().any(|l| l.text == ack))
            });
            assert!(!b.room().unwrap().members.iter().any(|m| m.ready), "{ack}");
            check_host_start(&mut a, false);
        }
        begin(&mut a, &mut b, &clock);
        for c in [&a, &b] {
            check_order(c);
            let session = c.session.as_ref().unwrap();
            assert_eq!(session.speed, 2);
            assert_eq!(tick_of(c), tick + c.lockstep().unwrap().ran() as i32);
            assert_eq!(session.play.game.replay().setup, file.core.journal.setup);
        }
        agree(&mut a, &mut b, &clock, tick + 65);
        // Model another 20 minutes of active play without making the test
        // or the simulated game run longer (S-0414 claim 23).
        let played = file.core.view.clock_units + 20 * 60 * 60;
        for c in [&mut a, &mut b] {
            c.session.as_mut().unwrap().play.clock_units = played;
        }
        let kept = b.settings.rejoin.clone().unwrap();
        assert!(kept.options_digest.is_some());
        drop(b);
        pump(&clock, &mut [&mut a], "Cy left", |c| {
            notice(c[0], |s| s.starts_with("Cy left the game"))
        });
        let mut b = player(&relay, "Cy", None);
        b.settings.rejoin = Some(kept);
        press_menu(&mut b, MenuHit::Multiplayer);
        press_net(&mut b, NetHit::Reconnect);
        pump(&clock, &mut [&mut a, &mut b], "saved match rejoined", |c| {
            assert!(c[1].networked(), "{:?}", c[1].net_status());
            notice(c[1], |s| s == "You are back in the game.")
        });
        let after = tick_of(&a);
        agree(&mut a, &mut b, &clock, after + 35);
        check_order(&b);
        panel(&mut b);
        let resaved = MatchFile::decode(export(&mut b, Hit::Save)).unwrap();
        assert!(resaved.core.view.clock_units >= played);
        assert!(resaved.core.view.clock_units < played * 2);
        assert_eq!(resaved.core.journal.ticks, tick_of(&b));
        assert_eq!(
            resaved.core.journal.mod_options,
            file.core.journal.mod_options
        );
        assert_eq!(
            resaved.core.hash,
            b.session.as_ref().unwrap().play.game.state_hash()
        );
        drop(a);
        drop(b);

        let mut solo = player(&relay, "Ann", None);
        from_disk(&mut solo, &clock, bytes);
        check_host_start(&mut solo, false);
        press_room(&mut solo, SetupHit::Idle(1, true));
        pump(&clock, &mut [&mut solo], "explicit idle", |c| {
            c[0].room().unwrap().idle[1]
        });
        check_host_start(&mut solo, true);
        screen(&mut solo, "saved-idle");
        press_room(&mut solo, SetupHit::Start_);
        pump(&clock, &mut [&mut solo], "one participant", |c| {
            assert!(c[0].networked(), "{:?}", c[0].net_status());
            tick_of(c[0]) >= tick + 6
        });
        assert_eq!(tick_of(&solo), tick + solo.lockstep().unwrap().ran() as i32);
        panel(&mut solo);
        hit(&mut solo, Hit::Include);
        let again = export(&mut solo, Hit::Save);
        let annotated = MatchFile::decode(again.clone()).unwrap();
        assert_eq!(annotated.core.roster, file.core.roster);
        let replay = export(&mut solo, Hit::Export);
        drop(solo);
        let mut watch = player(&relay, "Observer", None);
        panel(&mut watch);
        read(&mut watch, replay);
        hit(&mut watch, Hit::Watch);
        hit(&mut watch, Hit::More);
        hit(&mut watch, Hit::Edge(true));
        assert_eq!(
            watch.session.as_ref().unwrap().play.game.state_hash(),
            annotated.core.hash
        );
        let mut next = player(&relay, "Bea", None);
        from_disk(&mut next, &clock, again);
        assert!(!next.room().unwrap().idle.contains(&true));
        assert_eq!(next.room().unwrap().members[0].row, 1);
    });
}

fn private_save(relay: &Relay, clock: &Clock, package: Option<&[u8]>) -> Bytes {
    let mut a = player(relay, "Ann", package);
    let mut b = player(relay, "Bea", package);
    press_menu(&mut a, MenuHit::Multiplayer);
    press_net(&mut a, NetHit::Host);
    if package.is_some() {
        press_net(&mut a, NetHit::Private);
    }
    pump(clock, &mut [&mut a], "private host", |c| {
        c[0].room_code().is_some()
    });
    press_room(&mut a, SetupHit::Kind(1, -1));
    pump(clock, &mut [&mut a], "open seat", |c| {
        c[0].room().unwrap().setup.slots[1].kind == SlotKind::Human
    });
    press_menu(&mut b, MenuHit::Multiplayer);
    b.netform.code = a.room_code().unwrap().to_owned();
    press_net(&mut b, NetHit::Join);
    pump(clock, &mut [&mut a, &mut b], "installed content", |c| {
        assert!(c[1].networked(), "{:?}", c[1].net_status());
        c.iter()
            .all(|p| p.room().is_some_and(|r| r.members.len() == 2))
    });
    begin(&mut a, &mut b, clock);
    agree(&mut a, &mut b, clock, 12);
    panel(&mut a);
    if package.is_some() {
        hit(&mut a, Hit::Include);
    }
    export(&mut a, Hit::Save)
}

#[test]
fn keyboard_chat_reveals_the_input_below_saved_seats() {
    use crate::game::client::{Key, access_tests::key};
    on_stack(|| {
        let (_rt, relay) = relay(175);
        let clock = Clock::new();
        let data = private_save(&relay, &clock, None);
        let mut a = player(&relay, "Ann", None);
        from_disk(&mut a, &clock, data);
        a.resize((360, 400));
        let _ = a.frame();
        assert!(a.chat_field.is_none());
        key(&mut a, Key::Enter);
        a.typed("Who wants the second seat?");
        let _ = a.frame();
        screen(&mut a, "saved-chat");
        let field = a.chat_field.expect("show the message before sending");
        assert!(field.bottom() < a.scroll_metrics.viewport.bottom());
        key(&mut a, Key::Escape);

        // A partially clipped hit area also needs to reveal the whole input.
        let gap = a.scroll_metrics.viewport.bottom() - field.bottom();
        a.scroll_screen(-gap - field.h / 2);
        let _ = a.frame();
        let part = a.chat_field.unwrap();
        assert!(part.h < field.h);
        click(&mut a, part);
        let _ = a.frame();
        assert_eq!(a.chat_field, Some(field));
    });
}

#[test]
fn readiness_does_not_activate_a_press_on_disabled_resume() {
    on_stack(|| {
        let (_rt, relay) = relay(174);
        let clock = Clock::new();
        let data = private_save(&relay, &clock, None);
        let mut a = player(&relay, "Ann", None);
        let mut b = player(&relay, "Bea", None);
        from_disk(&mut a, &clock, data);
        ask(&mut a, &mut b, &clock);
        accept(&mut a, &mut b, &clock);

        // Both screens have the same size. Ready is enabled for the
        // guest but the host's Resume at that position is still disabled.
        let _ = b.frame();
        let point = b.setup_targets.rect_of(&SetupHit::Start_).unwrap().centre();
        assert_eq!(a.setup_targets.hit(point), None);
        a.touch(
            touch::Phase::Start,
            7,
            point,
            clock.now(),
            Modifiers::default(),
        );
        press_room(&mut b, SetupHit::Start_);
        pump(&clock, &mut [&mut a, &mut b], "enable Resume", |c| {
            c[0].room().unwrap().members.iter().any(|m| m.ready)
        });
        let _ = a.frame();
        assert_eq!(a.setup_targets.hit(point), Some(SetupHit::Start_));
        a.touch(
            touch::Phase::End,
            7,
            point,
            clock.now(),
            Modifiers::default(),
        );
        a.say("still waiting");
        pump(&clock, &mut [&mut a, &mut b], "release delivered", |c| {
            c[1].chat_lines().iter().any(|l| l.text == "still waiting")
        });
        assert!(a.net.as_ref().unwrap().begin.is_none());
        assert!(b.net.as_ref().unwrap().begin.is_none());
    });
}

#[test]
fn base_only_save_checks_peers_without_adopting_unrelated_menu_mods() {
    on_stack(|| {
        let (_rt, relay) = relay(172);
        let clock = Clock::new();
        let data = private_save(&relay, &clock, None);
        let file = MatchFile::decode(data.clone()).unwrap();
        assert!(file.core.mods.is_empty());
        // A valid receipt and journal alone can recover a local copy but
        // a changed multiplayer snapshot cannot be trusted for lockstep.
        let mut changed = file.clone();
        changed.core.hash = "0".repeat(64);
        let mut a = player(&relay, "Ann", Some(&example()));
        panel(&mut a);
        read(&mut a, changed.encode(false, false).unwrap().into());
        hit(&mut a, Hit::Host);
        assert!(a.files.host.is_none() && !a.networked() && a.session.is_none());
        assert!(a.frame().0.texts().join(" ").contains("verify"));
        hit(&mut a, Hit::Back);
        let mut changed = file.clone();
        let roster = changed.core.roster.as_mut().unwrap();
        roster.setup.speed = (roster.setup.speed + 1) % 7;
        read(&mut a, changed.encode(false, false).unwrap().into());
        hit(&mut a, Hit::Host);
        assert!(a.files.host.is_none() && !a.networked() && a.session.is_none());
        assert!(a.frame().0.texts().join(" ").contains("settings differ"));
        hit(&mut a, Hit::Back);
        hit(&mut a, Hit::Back);
        // Lose the snapshot while retaining the exact journal. The new
        // loader job must also run after a successful incremental rebuild.
        let mut without_snapshot = file.clone();
        without_snapshot.snapshot = None;
        from_disk(
            &mut a,
            &clock,
            without_snapshot.encode(false, false).unwrap().into(),
        );
        let mut b = player(&relay, "Bea", None);
        b.build.push_str("-different");
        press_menu(&mut b, MenuHit::Multiplayer);
        b.netform.code = a.room_code().unwrap().to_owned();
        press_net(&mut b, NetHit::Join);
        pump(&clock, &mut [&mut a, &mut b], "incompatible build", |c| {
            !c[1].networked()
        });
        assert!(b.net_status.0.contains("build"), "{:?}", b.net_status);
        assert!(b.session.is_none());
        let mut b = player(&relay, "Bea", None);
        b.mount(files_with_rules(
            &BASE.replace("Strength=50", "Strength=51"),
        ));
        finish(&mut b);
        ask(&mut a, &mut b, &clock);
        press_net(&mut b, NetHit::Accept);
        pump(
            &clock,
            &mut [&mut a, &mut b],
            "incompatible game folder",
            |c| !c[1].networked(),
        );
        assert!(
            b.net_status.0.to_lowercase().contains("rules"),
            "{:?}",
            b.net_status
        );
        assert!(b.session.is_none());
        assert_eq!(a.room().unwrap().members.len(), 1);
        check_host_start(&mut a, false);
        let mut b = player(&relay, "Cy", Some(&example()));
        ask(&mut a, &mut b, &clock);
        accept(&mut a, &mut b, &clock);
        begin(&mut a, &mut b, &clock);
        for p in [&a, &b] {
            assert!(p.active_mod().is_some());
            assert!(p.match_package().is_none());
            assert_eq!(
                p.session.as_ref().unwrap().play.game.replay().rules_hash,
                file.core.journal.rules_hash
            );
        }
        agree(&mut a, &mut b, &clock, file.core.journal.ticks + 20);
    });
}

#[test]
fn sharing_a_private_save_does_not_turn_on_dormant_mod_scripts() {
    on_stack(|| {
        let (_rt, relay) = relay(173);
        let clock = Clock::new();
        let data = private_save(&relay, &clock, Some(&water(true)));
        let file = MatchFile::decode(data.clone()).unwrap();
        assert_eq!(file.core.mods.len(), 1);
        assert!(file.core.mods[0].scripts.gameplay > 0);
        assert!(!file.core.roster.as_ref().unwrap().shared_scripts);
        assert_eq!(
            file.core.roster.as_ref().unwrap().option_source,
            Some(OptionSource::LocalRulesOnly)
        );
        assert!(file.core.journal.mod_options.is_empty());
        let mut a = player(&relay, "Ann", None);
        let mut b = player(&relay, "Bea", None);
        from_disk(&mut a, &clock, data);
        ask(&mut a, &mut b, &clock);
        accept(&mut a, &mut b, &clock);
        begin(&mut a, &mut b, &clock);
        for p in [&a, &b] {
            let g = &p.session.as_ref().unwrap().play.game;
            assert_eq!(g.gameplay_script_count(), 0);
            assert!(g.replay().mod_options.is_empty());
            assert_eq!(g.replay().rules_hash, file.core.journal.rules_hash);
        }
        agree(&mut a, &mut b, &clock, file.core.journal.ticks + 20);
    });
}
