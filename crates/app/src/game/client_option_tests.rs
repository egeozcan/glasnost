//! Exercise the real setup and transfer flows over the scripted transport.
use super::*;
use crate::game::client::{generation_tests::press, records::tests::on_stack};
use glasnost_sim::mod_options::{ModOptions, Value};

fn package() -> Vec<u8> {
    zip(&[(
        "mod.json",
        br#"{"schema":1,"id":"tide","name":"Tide","version":"1",
        "options":[
           {"type":"bool","key":"waves","label":"Enable waves","default":true},
           {"type":"int","key":"tickets","label":"Tickets","default":5,"min":0,"max":100,"step":5},
           {"type":"enum","key":"sky","label":"Weather","default":"dry",
              "choices":[{"id":"dry","label":"Sun"},{"id":"wet","label":"Rain"}]}
        ]}"#,
    )])
}

fn local() -> Client {
    let mut c = mounted_guest();
    c.shell.screen = Screen::Menu;
    c.resize((1024, 768));
    c.select_mod(ModChoice::Loaded(Arc::new(
        ModPackage::parse(&package()).unwrap(),
    )));
    run_start(&mut c);
    assert!(c.active_mod().is_some(), "{}", c.status);
    c
}

fn preferences(c: &Client) -> ModOptions {
    c.settings.mod_options.resolve(c.active_mod().unwrap())
}

fn choose(c: &mut Client, hit: SetupHit, touch: bool) {
    let _ = c.frame();
    let at = c
        .setup_targets
        .rect_of(&hit)
        .unwrap_or_else(|| panic!("{hit:?} absent"))
        .centre();
    contact(c, touch, true, at);
    contact(c, touch, false, at);
}

struct Full;
impl crate::settings::Store for Full {
    fn read(&self) -> Option<String> {
        None
    }
    fn write(&self, _: &str) -> Result<(), String> {
        Err("full".into())
    }
}

fn two_maps() -> Client {
    use crate::game::client::generation_tests::files_with_titles;
    let mut c = scripted_client("Host");
    c.mount(files_with_titles("", false, "North", Some("South")));
    finish(&mut c);
    c.shell.screen = Screen::Menu;
    c.select_mod(ModChoice::Loaded(Arc::new(
        ModPackage::parse(&package()).unwrap(),
    )));
    run_start(&mut c);
    c
}

#[test]
fn host_dialog_keeps_the_focused_options_button_visible_before_a_second_key() {
    on_stack(|| {
        let mut c = mounted_guest();
        let mut library = ModLibrary::default();
        for i in 0..6 {
            let manifest = serde_json::json!({
                "schema":1, "name":format!("Tide {i}"),
                "options":[{"type":"bool","key":format!("waves{i}"),"label":"Waves","default":true}]
            });
            let bytes = zip(&[("mod.json", manifest.to_string().as_bytes())]);
            library
                .add(Arc::new(ModPackage::parse(&bytes).unwrap()))
                .unwrap();
        }
        c.package = library.resolve().unwrap();
        c.resize((320, 190));
        c.net_menu(NetHit::Host);
        let _ = c.frame();
        assert!(c.net_targets.rect_of(&NetHit::ModOptions).is_none());
        c.key(Key::Tab, true);
        c.key(Key::Tab, false);
        let scroll = c.screen_scroll;
        c.key(Key::Enter, true);
        c.key(Key::Enter, false);
        assert!(!c.options_open && c.net.is_none());
        assert_eq!(c.screen_scroll, scroll);
        let _ = c.frame();
        let button = c.net_targets.rect_of(&NetHit::ModOptions).unwrap();
        assert_eq!(c.net_focus.rect(&c.net_targets), Some(button));
        c.key(Key::Enter, true);
        assert!(c.options_open && c.net.is_none());
    });
}

#[test]
fn resizing_setup_rejects_queued_map_edits_until_redrawn() {
    fn resize_with_options_focused(c: &mut Client) {
        c.resize((320, 226));
        let _ = c.frame();
        c.key(Key::Tab, true);
        c.key(Key::Tab, false);
        let _ = c.frame();
        assert_eq!(c.setup_focus.at, Some(SetupHit::ModOptions));
        let map = SetupHit::Map(1);
        assert!(c.setup_targets.rect_of(&map).is_some());

        c.resize((320, 162));
        for key in [Key::Tab, Key::Right] {
            c.key(key, true);
            c.key(key, false);
        }
        let _ = c.frame();
        assert!(c.setup_targets.rect_of(&map).is_none());
        assert_eq!(c.setup_focus.at, Some(SetupHit::ModOptions));
        c.key(Key::Tab, true);
        c.key(Key::Tab, false);
        let _ = c.frame();
        assert_eq!(c.setup_focus.at, Some(map));
        assert!(c.setup_targets.rect_of(&map).is_some());
    }

    on_stack(|| {
        let mut local = two_maps();
        local.menu_press(MenuHit::Skirmish);
        resize_with_options_focused(&mut local);
        assert_eq!(local.shell.setup.as_ref().unwrap().map, 0);

        let mut host = two_maps();
        host.resize((1024, 768));
        let (_room, wire) = create(&mut host, false);
        resize_with_options_focused(&mut host);
        assert!(take_sent(&wire).0.is_empty());
    });
}

#[test]
fn room_reveals_the_map_after_options_before_sending_an_edit() {
    on_stack(|| {
        let mut host = two_maps();
        host.resize((1024, 768));
        let (mut room, w) = create(&mut host, false);
        host.resize((320, 162));
        let _ = host.frame();
        let map = SetupHit::Map(1);
        assert!(host.setup_targets.rect_of(&map).is_none());
        host.key(Key::Tab, true);
        host.key(Key::Tab, false);
        let _ = host.frame();
        assert_eq!(host.setup_focus.at, Some(SetupHit::ModOptions));
        let leave = host.setup_targets.rect_of(&SetupHit::Back).unwrap();
        host.key(Key::Tab, true);
        host.key(Key::Tab, false);
        assert_eq!(host.setup_focus.at, Some(map));
        let scroll = host.screen_scroll;
        host.key(Key::Right, true);
        host.key(Key::Right, false);
        assert!(take_sent(&w).0.is_empty());
        assert_eq!(host.screen_scroll, scroll);
        assert_eq!(host.setup_targets.hit(leave.centre()), Some(SetupHit::Back));

        let _ = host.frame();
        let visible = host.setup_targets.rect_of(&map).unwrap();
        let logical = host.setup_focus.rect(&host.setup_targets).unwrap();
        assert_eq!((visible.y, visible.h), (logical.y, logical.h));
        assert_eq!(host.setup_targets.hit(visible.centre()), Some(map));
        host.key(Key::Right, true);
        host.key(Key::Right, false);
        let sent = take_sent(&w).0;
        let [ToRelay::Edit(edit @ Edit::Map(_))] = sent.as_slice() else {
            panic!("{sent:?}");
        };
        room.edit(member(0), edit).unwrap();
        tell(&w, &FromRelay::Room(room.view(member(0))));
        host.update(host.clock + 1);
        assert!(host.frame().0.texts().join(" ").contains("South"));
        send_edit(&mut host, &w, &mut room, SetupHit::Map(-1));
        assert!(host.frame().0.texts().join(" ").contains("North"));
    });
}

#[test]
fn skirmish_reveals_the_map_after_options_before_keyboard_edits() {
    on_stack(|| {
        for size in [(320, 162), (1024, 768)] {
            let mut c = two_maps();
            c.resize(size);
            c.menu_press(MenuHit::Skirmish);
            let _ = c.frame();
            let map = SetupHit::Map(1);
            let short = size.0 == 320;
            assert_eq!(c.setup_targets.rect_of(&map).is_none(), short);
            let options = c.setup_targets.rect_of(&SetupHit::ModOptions).unwrap();
            if short {
                c.key(Key::Tab, true);
                c.key(Key::Tab, false);
                assert_eq!(c.setup_focus.at, Some(SetupHit::ModOptions));
                let _ = c.frame();
            }
            c.key(Key::Tab, true);
            c.key(Key::Tab, false);
            assert_eq!(c.setup_focus.at, Some(map));
            if short {
                // A second key can arrive before the first scrolled frame.
                assert!(c.setup_targets.hit(options.centre()).is_none());
                c.key(Key::Right, true);
                c.key(Key::Right, false);
                assert_eq!(c.shell.setup.as_ref().unwrap().map, 0);
            }
            let _ = c.frame();
            let visible = c.setup_targets.rect_of(&map).unwrap();
            let logical = c.setup_focus.rect(&c.setup_targets).unwrap();
            assert_eq!((visible.y, visible.h), (logical.y, logical.h));
            assert_eq!(c.setup_targets.hit(visible.centre()), Some(map));
            c.key(Key::Right, true);
            c.key(Key::Right, false);
            assert_eq!(c.shell.setup.as_ref().unwrap().map, 1);
            assert!(c.frame().0.texts().join(" ").contains("South"));
            choose(&mut c, SetupHit::Map(-1), false);
            assert_eq!(c.shell.setup.as_ref().unwrap().map, 0);
            assert!(c.frame().0.texts().join(" ").contains("North"));
        }
    });
}

#[test]
fn minimum_height_options_accept_keyboard_input_and_discard_held_arrows() {
    on_stack(|| {
        let mut c = local();
        c.menu_press(MenuHit::Skirmish);
        let _ = c.frame();
        c.key(Key::Down, true);
        assert!(c.held[3]);
        c.setup_press(SetupHit::ModOptions);
        c.key(Key::Down, false);
        assert_eq!(c.held, [false; 4]);
        c.resize((320, 96));
        let _ = c.frame();
        assert_eq!(c.scroll_metrics.viewport.h, 44);
        let before = preferences(&c);
        let done = c.setup_targets.rect_of(&SetupHit::OptionsDone).unwrap();
        c.key(Key::Tab, true);
        c.key(Key::Tab, false);
        let scroll = c.screen_scroll;
        c.key(Key::Enter, true);
        c.key(Key::Enter, false);
        assert_eq!(preferences(&c), before);
        assert_eq!(c.screen_scroll, scroll);
        assert_eq!(
            c.setup_targets.hit(done.centre()),
            Some(SetupHit::OptionsDone)
        );
        let _ = c.frame();
        assert_eq!(c.setup_focus.at, Some(SetupHit::OptionEdit(0, 1)));
        let toggle = c.setup_focus.rect(&c.setup_targets).unwrap();
        assert_eq!(toggle.intersect(&c.scroll_metrics.viewport), toggle);
        c.key(Key::Enter, true);
        assert_ne!(preferences(&c), before);
    });
}

#[test]
fn absent_storage_warns_but_keeps_the_session_choice() {
    on_stack(|| {
        let mut c = local();
        c.store = None;
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::ModOptions);
        let before = preferences(&c);
        choose(&mut c, SetupHit::OptionEdit(0, 1), false);
        assert_ne!(before, preferences(&c));
        assert_eq!(c.shell.setup.as_ref().unwrap().mod_options, preferences(&c));
        assert!(
            c.frame()
                .0
                .texts()
                .concat()
                .contains("Could not save options")
        );
    });
}

#[test]
fn host_can_repeat_keyboard_steps_and_see_a_late_storage_failure() {
    on_stack(|| {
        let mut host = local();
        let (mut room, w) = create(&mut host, false);
        choose(&mut host, SetupHit::ModOptions, false);
        let _ = host.frame();
        for _ in 0..3 {
            host.key(Key::Tab, true);
            host.key(Key::Tab, false);
        }
        for last in [false, true] {
            assert_eq!(host.setup_focus.at, Some(SetupHit::OptionEdit(1, 1)));
            host.key(Key::Right, true);
            host.key(Key::Right, false);
            let sent = take_sent(&w).0;
            let [ToRelay::Edit(edit)] = sent.as_slice() else {
                panic!("{sent:?}")
            };
            room.edit(member(0), edit).unwrap();
            if last {
                host.store = Some(Box::new(Full));
                host.key(Key::Escape, true);
            }
            tell(&w, &FromRelay::Room(room.view(member(0))));
            if last {
                // A new guest's broadcast follows the acknowledgement in
                // the same network pump, before either can be presented.
                let info = room.info();
                let join = ToRelay::Join {
                    code: info.code,
                    name: "Guest".into(),
                    build: info.build,
                    rules_hash: info.rules_hash,
                    content: info.offer.map(|offer| offer.id),
                    map_hash: info.map.hash,
                    option_layout_selected: info.option_layout_selected,
                };
                room.join(member(1), &join).unwrap();
                tell(&w, &FromRelay::Room(room.view(member(0))));
            }
            host.update(host.clock + 1);
            if !last {
                // The old targets were invalidated, but the next key
                // must not lose the cursor while waiting for the redraw.
                host.key(Key::Enter, true);
                host.key(Key::Enter, false);
                assert!(take_sent(&w).0.is_empty());
            }
            let frame = host.frame().0;
            if last {
                assert!(!host.options_open);
                assert!(frame.texts().concat().contains("Could not save options"));
            }
        }
        assert_eq!(preferences(&host), room.view(member(0)).setup.mod_options);
    });
}

#[test]
fn host_sees_storage_failure_and_stale_start_refusal_together() {
    use glasnost_net::lobby::Refusal;
    use glasnost_ui::setup::SlotKind;
    on_stack(|| {
        let mut host = local();
        let (mut room, w) = create(&mut host, false);
        room.edit(
            member(0),
            &Edit::Row {
                row: 1,
                kind: SlotKind::Ai,
            },
        )
        .unwrap();
        tell(&w, &FromRelay::Room(room.view(member(0))));
        host.update(host.clock + 1);
        host.store = Some(Box::new(Full));
        choose(&mut host, SetupHit::ModOptions, false);
        choose(&mut host, SetupHit::OptionEdit(0, 1), false);
        choose(&mut host, SetupHit::OptionsDone, false);
        choose(&mut host, SetupHit::Start_, false);
        let sent = take_sent(&w).0;
        let [ToRelay::Edit(edit), ToRelay::Start { seat_revision }] = sent.as_slice() else {
            panic!("{sent:?}");
        };
        room.edit(member(0), edit).unwrap();
        tell(&w, &FromRelay::Room(room.view(member(0))));
        let refusal = room
            .start(
                member(0),
                27,
                glasnost_net::Params::default(),
                *seat_revision,
            )
            .err()
            .unwrap();
        assert_eq!(refusal, Refusal::SeatsChanged);
        tell(&w, &FromRelay::Refused(refusal));
        host.update(host.clock + 1);
        for size in [(1024, 768), (320, 280), (600, 320)] {
            host.resize(size);
            let frame = host.frame().0;
            let text = frame.texts().join(" ");
            assert!(
                text.contains("Refused: the setup or seats changed"),
                "{size:?} {text}"
            );
            assert!(text.contains("Could not save options"), "{size:?} {text}");
            assert!(host.setup_targets.rect_of(&SetupHit::Start_).is_some());
        }
    });
}

#[test]
fn host_storage_warning_survives_panel_close_and_hidden_room_footer() {
    on_stack(|| {
        let mut host = local();
        let (mut room, w) = create(&mut host, false);
        host.store = Some(Box::new(Full));
        choose(&mut host, SetupHit::ModOptions, false);
        send_edit(&mut host, &w, &mut room, SetupHit::OptionEdit(0, 1));
        // Close after the acknowledgement but before painting the panel.
        host.key(Key::Escape, true);
        host.key(Key::Escape, false);
        host.resize((320, 280));
        host.key(Key::Enter, true);
        host.key(Key::Enter, false);
        assert!(host.typing());
        assert!(
            !host
                .frame()
                .0
                .texts()
                .concat()
                .contains("Could not save options")
        );
        tell(&w, &FromRelay::Room(room.view(member(0))));
        host.update(host.clock + 1);
        host.key(Key::Escape, true);
        assert!(
            host.frame()
                .0
                .texts()
                .concat()
                .contains("Could not save options")
        );
    });
}

#[test]
fn removing_a_generated_map_trims_seats_only_for_the_actual_replacement() {
    use glasnost_ui::setup::SlotKind;
    on_stack(|| {
        for keep_four in [true, false] {
            let mut c = local();
            let install = c.install.as_mut().unwrap();
            assert_eq!(install.maps[0].1.starts, 2);
            if keep_four {
                let mut next = install.maps[0].clone();
                next.1.starts = 4;
                next.1.label = "Four".into();
                install.maps.push(next);
            }
            c.menu_press(MenuHit::Skirmish);
            c.setup_press(SetupHit::OpenMaps);
            press(&mut c, GenHit::Open);
            press(&mut c, GenHit::Use);
            c.shell.picker.query.players = 4;
            c.refilter_maps();
            let setup = c.shell.setup.as_mut().unwrap();
            assert_eq!(c.map_list.entries()[setup.map].starts, 4);
            setup.slots[2].kind = SlotKind::Ai;
            setup.slots[3].kind = SlotKind::Ai;
            setup.slots[1].start = Some(3);
            c.setup_press(SetupHit::ModOptions);
            choose(&mut c, SetupHit::OptionEdit(0, 1), false);
            let setup = c.shell.setup.as_ref().unwrap();
            assert_eq!(setup.map, usize::from(keep_four));
            let expected = if keep_four {
                SlotKind::Ai
            } else {
                SlotKind::Closed
            };
            assert_eq!(setup.slots[2].kind, expected);
            assert_eq!(setup.slots[3].kind, expected);
            assert_eq!(setup.slots[1].start, keep_four.then_some(3));
        }
    });
}

#[test]
fn escape_before_redraw_cannot_hide_a_local_map_change() {
    on_stack(|| {
        for storage_fails in [false, true] {
            let mut c = local();
            c.store = Some(if storage_fails {
                Box::new(Full)
            } else {
                Box::new(Kept::default())
            });
            c.menu_press(MenuHit::Skirmish);
            c.setup_press(SetupHit::OpenMaps);
            press(&mut c, GenHit::Open);
            press(&mut c, GenHit::Use);
            assert!(c.generation.selected.is_some());
            choose(&mut c, SetupHit::ModOptions, false);
            choose(&mut c, SetupHit::OptionEdit(0, 1), false);
            c.key(Key::Escape, true);
            c.key(Key::Escape, false);
            assert!(c.generation.selected.is_none());
            assert!(c.options_open);
            let text = c.frame().0.texts().join(" ");
            assert!(text.contains("Generate a new map"));
            assert_eq!(text.contains("Could not save options"), storage_fails);
            c.key(Key::Escape, true);
            assert!(!c.options_open);
        }
    });
}

#[test]
fn skirmish_edits_invalidate_generated_layouts_and_bind_the_started_game() {
    on_stack(|| {
        let mut c = local();
        c.store = Some(Box::new(Full));
        c.menu_press(MenuHit::Skirmish);
        c.setup_press(SetupHit::OpenMaps);
        press(&mut c, GenHit::Open);
        press(&mut c, GenHit::Use);
        assert!(c.generation.selected.is_some());
        choose(&mut c, SetupHit::ModOptions, false);
        choose(&mut c, SetupHit::OptionEdit(0, 1), true);
        assert!(c.generation.selected.is_none());
        assert_eq!(c.shell.setup.as_ref().unwrap().map, 0);
        let text = c.frame().0.texts().join(" ");
        assert!(text.contains("Could not save options"));
        assert!(text.contains("Generate a new map"));
        choose(&mut c, SetupHit::OptionEdit(1, 1), false);
        assert!(c.frame().0.texts().join(" ").contains("Generate a new map"));
        choose(&mut c, SetupHit::OptionEdit(2, 1), false);
        let mut expected = c.active_mod().unwrap().option_defaults();
        expected.set("tide", "waves", Value::Bool(false)).unwrap();
        expected.set("tide", "tickets", Value::Int(10)).unwrap();
        expected
            .set("tide", "sky", Value::Enum("wet".into()))
            .unwrap();
        assert_eq!(preferences(&c), expected);
        c.key(Key::Escape, true);
        assert!(!c.options_open);
        choose(&mut c, SetupHit::Start_, false);
        run_start(&mut c);
        assert_eq!(
            c.session.as_ref().unwrap().play.game.replay().mod_options,
            expected
        );
    });
}

fn create(host: &mut Client, layout: bool) -> (Room, Shared) {
    host.shell.screen = Screen::Multiplayer;
    host.net_menu(NetHit::Host);
    if !layout {
        press_net(host, NetHit::ModOptions);
        choose(host, SetupHit::OptionEdit(1, 1), false);
        choose(host, SetupHit::OptionsDone, false);
    }
    press_net(host, NetHit::Share { layout });
    let w = last_wire();
    let sent = take_sent(&w).0;
    let [msg @ ToRelay::Create { .. }] = sent.as_slice() else {
        panic!("{sent:?}")
    };
    let room = Room::create(CODE.into(), member(0), msg).unwrap();
    tell(&w, &FromRelay::Room(room.view(member(0))));
    host.update(100);
    assert_eq!(host.shell.screen, Screen::Room, "{:?}", host.net_status);
    (room, w)
}

fn send_edit(c: &mut Client, w: &Shared, room: &mut Room, hit: SetupHit) {
    let old = preferences(c);
    choose(c, hit, false);
    assert_eq!(preferences(c), old);
    let sent = take_sent(w).0;
    let [ToRelay::Edit(edit)] = sent.as_slice() else {
        panic!("{sent:?}")
    };
    if matches!(edit, Edit::ModOption { .. }) {
        // An older request may be refused between send and confirmation.
        tell(
            w,
            &FromRelay::Refused(glasnost_net::lobby::Refusal::ChatTooFast),
        );
    }
    room.edit(member(0), edit).unwrap();
    tell(w, &FromRelay::Room(room.view(member(0))));
    c.update(c.clock + 1);
}

#[test]
fn confirmed_host_edits_clear_guest_gestures_and_freeze_the_same_values_on_both_clients() {
    on_stack(|| {
        let mut host = local();
        host.netform.name = "A".into();
        let (mut room, hw) = create(&mut host, false);
        assert_eq!(preferences(&host), room.view(member(0)).setup.mod_options);
        let (mut guest, gw) = guest();
        guest.resize((1024, 768));
        let offer = room.info().offer.unwrap();
        consent(&mut guest, &gw, &offer);
        tell(&gw, &chunk(&offer, package()));
        guest.update(200);
        run_start(&mut guest);
        assert!(matches!(
            take_sent(&gw).0.as_slice(),
            [ToRelay::Peek { .. }]
        ));
        tell(&gw, &FromRelay::Info(room.info()));
        guest.update(250);
        let sent = take_sent(&gw).0;
        let [join @ ToRelay::Join { .. }] = sent.as_slice() else {
            panic!("{sent:?}")
        };
        room.join(member(1), join).unwrap();
        tell(&hw, &FromRelay::Room(room.view(member(0))));
        tell(&gw, &FromRelay::Room(room.view(member(1))));
        host.update(300);
        guest.update(300);
        choose(&mut guest, SetupHit::ModOptions, false);
        let _ = guest.frame();
        assert!(
            guest
                .setup_targets
                .rect_of(&SetupHit::OptionEdit(0, 1))
                .is_none()
        );
        guest.room_press(SetupHit::OptionEdit(0, 1));
        assert!(take_sent(&gw).0.is_empty());
        guest.resize((320, 180));
        let _ = guest.frame();
        guest.key(Key::Tab, true);
        guest.key(Key::Enter, true);
        assert!(!guest.options_open);
        guest.resize((1024, 768));
        choose(&mut host, SetupHit::ModOptions, false);
        for (index, touch) in [(0, false), (1, true), (2, false)] {
            let v = room.view(member(1));
            room.set_ready(member(1), true, &v.map.hash, v.seat_revision)
                .unwrap();
            tell(&gw, &FromRelay::Room(room.view(member(1))));
            guest.update(guest.clock + 1);
            let _ = guest.frame();
            let at = guest
                .setup_targets
                .rect_of(&SetupHit::Start_)
                .unwrap()
                .centre();
            contact(&mut guest, touch, true, at);
            send_edit(&mut host, &hw, &mut room, SetupHit::OptionEdit(index, 1));
            let view = room.view(member(1));
            assert_eq!(view.setup.mod_options, preferences(&host));
            tell(&gw, &FromRelay::Room(view));
            guest.update(guest.clock + 1);
            let _ = guest.frame();
            contact(&mut guest, touch, false, at);
            assert!(take_sent(&gw).0.is_empty());
        }
        assert!(!guest.settings.to_text().contains("mod.options="));
        let v = room.view(member(1));
        room.set_ready(member(1), true, &v.map.hash, v.seat_revision)
            .unwrap();
        let started = room
            .start(
                member(0),
                27,
                glasnost_net::Params::default(),
                v.seat_revision,
            )
            .unwrap();
        for (index, c, w) in [(0, &mut host, &hw), (1, &mut guest, &gw)] {
            tell(
                w,
                &FromRelay::Begin(started.begin_for(member(index)).unwrap()),
            );
            c.update(400);
            run_start(c);
            assert!(!c.options_open);
            assert_eq!(
                c.shell.screen,
                Screen::Game,
                "{} {:?}",
                c.status,
                c.net_status
            );
            assert_eq!(
                c.session.as_ref().unwrap().play.game.replay().mod_options,
                v.setup.mod_options
            );
        }
        assert!(
            host.settings
                .rejoin
                .as_ref()
                .unwrap()
                .options_digest
                .is_some()
        );
        assert_eq!(
            host.session.as_ref().unwrap().play.game.state_hash(),
            guest.session.as_ref().unwrap().play.game.state_hash()
        );
    });
}

#[test]
fn switching_back_to_a_generated_alias_needs_confirmation_and_restores_its_inputs() {
    on_stack(|| {
        let mut host = local();
        host.menu_press(MenuHit::Skirmish);
        host.setup_press(SetupHit::OpenMaps);
        press(&mut host, GenHit::Open);
        press(&mut host, GenHit::Use);
        host.setup_press(SetupHit::Back);
        let map = &host.generation.selected.as_ref().unwrap().map;
        let i = host.install.as_mut().unwrap();
        i.map_hashes[0].clone_from(&map.hash);
        i.maps[0].1.starts = map.entry.starts;
        i.maps[0].1.label = "Generated map".into();
        let (mut room, w) = create(&mut host, true);
        let original = preferences(&host);
        choose(&mut host, SetupHit::ModOptions, false);
        let _ = host.frame();
        assert!(
            host.setup_targets
                .rect_of(&SetupHit::OptionEdit(0, 1))
                .is_none()
        );
        choose(&mut host, SetupHit::OptionsDone, false);
        send_edit(&mut host, &w, &mut room, SetupHit::Map(1));
        assert!(!room.info().option_layout_selected);
        choose(&mut host, SetupHit::ModOptions, false);
        send_edit(&mut host, &w, &mut room, SetupHit::OptionEdit(0, 1));
        choose(&mut host, SetupHit::OptionsDone, false);
        host.resize((320, 280));
        choose(&mut host, SetupHit::Map(1), false);
        host.key(Key::Enter, true);
        host.key(Key::Enter, false);
        assert!(host.typing());
        assert!(
            !host
                .frame()
                .0
                .texts()
                .concat()
                .contains("Press again to restore")
        );
        host.key(Key::Right, true);
        host.key(Key::Right, false);
        assert!(!host.typing());
        assert!(take_sent(&w).0.is_empty());
        host.resize((1024, 768));
        host.room_press(SetupHit::Map(1));
        assert!(take_sent(&w).0.is_empty());
        assert!(
            host.frame()
                .0
                .texts()
                .concat()
                .contains("Press again to restore")
        );
        choose(&mut host, SetupHit::ModOptions, false);
        choose(&mut host, SetupHit::OptionsDone, false);
        assert!(
            !host
                .frame()
                .0
                .texts()
                .concat()
                .contains("Press again to restore")
        );
        choose(&mut host, SetupHit::Map(1), false);
        assert!(take_sent(&w).0.is_empty());
        send_edit(&mut host, &w, &mut room, SetupHit::Map(1));
        assert!(room.info().option_layout_selected);
        assert_eq!(room.view(member(0)).setup.mod_options, original);
        assert_ne!(preferences(&host), original);
    });
}

#[test]
fn the_room_cannot_omit_options_change_them_silently_or_exceed_the_local_domain() {
    on_stack(|| {
        for (replacement, advance) in [(None, true), (Some(20), false), (Some(12), true)] {
            let mut host = local();
            let (room, w) = create(&mut host, false);
            let accepted = preferences(&host);
            let mut view = room.view(member(0));
            if let Some(n) = replacement {
                view.setup
                    .mod_options
                    .set("tide", "tickets", Value::Int(n))
                    .unwrap();
            } else {
                view.setup.mod_options = ModOptions::default();
            }
            if advance {
                view.seat_revision += 1;
            }
            tell(&w, &FromRelay::Room(view));
            host.update(200);
            assert!(host.room().is_none() && host.net_status.1);
            assert_eq!(preferences(&host), accepted);
        }
    });
}

#[test]
fn an_option_ticket_refuses_an_optionless_reconnect_before_loading() {
    on_stack(|| {
        let (offer, z) = example();
        let mut b = begins(&["A", "B"], 5).remove(1);
        let mut r = rejoin_entry(1);
        r.content = Some(offer.id);
        r.ticket = b.ticket;
        r.options_digest = Some([41; 32]);
        let mut c = mounted_guest();
        c.settings.rejoin = Some(r.clone());
        c.net_menu(NetHit::Reconnect);
        let w = last_wire();
        take_sent(&w);
        let mut playing = ready_room(&["A", "B"]).0.info();
        playing.offer = Some(offer.clone());
        playing.playing = true;
        playing
            .rules_hash
            .clone_from(&c.install.as_ref().unwrap().rules_hash);
        tell(&w, &FromRelay::Info(playing.clone()));
        c.update(100);
        assert!(matches!(
            take_sent(&w).0.as_slice(),
            [ToRelay::Fetch { .. }]
        ));
        tell(&w, &chunk(&offer, z));
        c.update(200);
        run_start(&mut c);
        assert!(matches!(take_sent(&w).0.as_slice(), [ToRelay::Peek { .. }]));
        b.content = r.content;
        b.rules_hash.clone_from(&playing.rules_hash);
        tell(&w, &FromRelay::Info(playing));
        c.update(250);
        assert!(matches!(
            take_sent(&w).0.as_slice(),
            [ToRelay::Rejoin { .. }]
        ));
        tell(&w, &FromRelay::Rejoined(b));
        c.update(300);
        failed(&c);
        assert!(c.job.is_none());
        assert_eq!(c.settings.rejoin, Some(r));
    });
}
