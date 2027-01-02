//! The connection and job boundaries of a shared room. The peer deliberately
//! stops, sends bad data, or changes the advertised files during a join.
use super::*;
use crate::game::client::generation_tests::{files, finish};
use crate::game::mod_package::tests::zip;
use glasnost_net::lobby::content::{CHUNK_BYTES, Chunk, FileInfo, ModInfo, Offer, Scripts};
use glasnost_ui::netmenu::share::Stage;

#[test]
fn cancelled_downloads_make_room_for_replacements_before_the_host_pumps() {
    use glasnost_net::hub::{Hub, Out};
    use glasnost_ui::setup::MAX_SLOTS;

    let mut hub = Hub::new(Limits::default(), Box::new(Fake(27)));
    let host = hub.connect(0).unwrap();
    let mut c = scripted_client("Host");
    let (offer, bytes) = example();
    c.package = ModLibrary::single(Arc::new(ModPackage::parse(&bytes).unwrap()))
        .resolve()
        .unwrap();
    c.shell.screen = Screen::Multiplayer;
    c.net_menu(NetHit::Host);
    c.net_menu(NetHit::Share { layout: false });
    let wire = last_wire();
    let deliver = |hub: &mut Hub| {
        for out in hub.take_out() {
            if let Out::Send { to, bytes } = out {
                assert_eq!(to, host);
                wire.borrow_mut().inbox.push_back(bytes.to_vec());
            }
        }
    };
    hub.receive(0, host, &wire.borrow_mut().sent.pop_front().unwrap());
    deliver(&mut hub);
    c.update(0);
    let request = lobby_wire::encode(&ToRelay::Fetch {
        code: c.room_code().unwrap().to_owned(),
        id: offer.id,
        offset: 0,
        resume: None,
    });

    // A full set of guests cancels and two new ones arrive before a
    // single frame. Deliver the hub's actual ordered messages as one batch.
    let first: Vec<_> = (1..MAX_SLOTS).map(|_| hub.connect(1).unwrap()).collect();
    for &to in &first {
        hub.receive(1, to, &request);
    }
    for to in first {
        hub.closed(2, to);
    }
    let replacements = [hub.connect(3).unwrap(), hub.connect(3).unwrap()];
    for to in replacements {
        hub.receive(3, to, &request);
    }
    deliver(&mut hub);
    for (time, guest) in [100, 140].into_iter().zip(replacements) {
        c.update(time);
        let sent = take_sent(&wire).0;
        assert!(
            matches!(sent.as_slice(), [ToRelay::Supply { to, chunk }]
            if *to == guest && chunk.bytes == bytes),
            "missing supply for {guest}"
        );
    }
}

fn mounted_guest() -> Client {
    let mut c = scripted_client("B");
    c.mount(files());
    finish(&mut c);
    c.shell.screen = Screen::Multiplayer;
    c
}

fn guest() -> (Client, Shared) {
    let mut c = mounted_guest();
    c.browser_connect = Some(|_, _| Ok(scripted("guest")));
    c.net_menu(NetHit::JoinBrowser);
    c.update(0);
    let _ = c.frame();
    (c, last_wire())
}

fn preview(w: &Shared, offer: &Offer) {
    let mut info = ready_room(&["A"]).0.info();
    info.offer = Some(offer.clone());
    info.open = 1;
    tell(w, &FromRelay::Info(info));
}

fn chunk(offer: &Offer, bytes: Vec<u8>) -> FromRelay {
    FromRelay::Content(Chunk {
        id: offer.id,
        offset: 0,
        bytes,
    })
}

fn single(scripts: Scripts, bytes: &[u8]) -> Offer {
    Offer::new(
        vec![ModInfo {
            name: "Dawn".into(),
            zip: FileInfo::of(bytes),
            scripts,
        }],
        None,
    )
    .unwrap()
}

fn example() -> (Offer, Vec<u8>) {
    let z = zip(&[
        ("mod.json", br#"{"schema":1,"name":"Dawn","ai":"bot.lua"}"#),
        ("bot.lua", b"memory.decisions = (memory.decisions or 0) + 1"),
    ]);
    let o = single(
        Scripts {
            ai: true,
            ..Default::default()
        },
        &z,
    );
    (o, z)
}

fn consent(c: &mut Client, w: &Shared, offer: &Offer) {
    preview(w, offer);
    assert!(
        c.background_pump(100),
        "an idle screen must redraw the offer"
    );
    assert!(matches!(c.sharing_stage(), Some(Stage::Offer)));
    let _ = c.frame();
    assert!(!c.background_pump(150));
    assert!(take_sent(w).0.is_empty());
    press_net(c, NetHit::Accept);
    assert!(
        matches!(take_sent(w).0.as_slice(), [ToRelay::Fetch {id, offset:0, resume:None,..}] if id == &offer.id)
    );
}

fn failed(c: &Client) {
    assert!(!c.networked() && c.net_status.1, "{:?}", c.net_status);
    assert!(c.vfs.is_some() && c.install.is_some());
    assert!(c.session.is_none() && c.active_mod().is_none());
    assert_eq!(c.shell.screen, Screen::Multiplayer);
    assert!(!c.busy() && c.job.is_none());
}

#[test]
fn a_failed_join_reveals_the_error_after_scrolling_to_the_submit_button() {
    use glasnost_net::lobby::Refusal;
    use glasnost_ui::{draw::Prim, font};
    for code in ["AB", "12345678"] {
        let mut c = mounted_guest();
        c.resize((320, 240));
        c.netform.code = code.into();
        let _ = c.frame();
        c.scroll_screen(i32::MAX);
        let _ = c.frame();
        assert!(c.screen_scroll > 0);
        let join = c.net_targets.rect_of(&NetHit::Join).unwrap();
        crate::game::client::access_tests::click(&mut c, join);
        let held = if code.len() == 8 {
            c.update(0);
            let _ = c.frame();
            let back = c.net_targets.rect_of(&NetHit::Back).unwrap().centre();
            c.pointer_down(Button::Left, back);
            let wire = last_wire();
            tell(&wire, &FromRelay::Refused(Refusal::NoRoom));
            c.update(100);
            Some(back)
        } else {
            None
        };
        failed(&c);
        assert!(c.net_targets.list.is_empty(), "{code}");
        let draw = c.frame().0;
        let viewport = c.scroll_metrics.viewport;
        let reason = &c.net_status.0;
        assert!(draw.texts().concat().contains(reason));
        let first = draw
            .prims
            .iter()
            .find_map(|p| {
                let Prim::Clip { rect, list } = p else {
                    return None;
                };
                if *rect != viewport {
                    return None;
                }
                list.prims.iter().find_map(|line| match line {
                    Prim::Text { text, y, .. } if !text.is_empty() && reason.starts_with(text) => {
                        Some(*y)
                    }
                    _ => None,
                })
            })
            .expect("first error line in the scrolling form");
        assert!(
            first >= viewport.y && first + font::GLYPH_ROWS <= viewport.bottom(),
            "{code} y={first} {viewport:?}"
        );
        assert_eq!(c.screen_scroll, 0, "{code}");
        if let Some(back) = held {
            assert_eq!(c.net_targets.hit(back), Some(NetHit::Back));
            c.pointer_up(Button::Left, back, Modifiers::default());
            failed(&c);
        }
    }
}

#[test]
fn an_invalid_generated_map_is_identified_with_or_without_shared_mods() {
    for include_mods in [false, true] {
        let (mut c, w) = guest();
        let (single, zip) = example();
        let (mods, mut bytes) = if include_mods {
            (single.mods, zip)
        } else {
            (vec![], vec![])
        };
        let invalid = b"no layout";
        let offer = Offer::new(mods, Some(FileInfo::of(invalid))).unwrap();
        bytes.extend_from_slice(invalid);
        consent(&mut c, &w, &offer);
        tell(&w, &chunk(&offer, bytes));
        c.update(200);
        run_start(&mut c);
        failed(&c);
        let reason = &c.net_status.0;
        assert!(reason.contains("Generated map"), "{reason}");
        assert!(!reason.contains("this mod"), "{reason}");
    }
}

#[test]
fn a_long_room_diagnostic_is_readable_with_only_the_keyboard() {
    use crate::game::client::access_tests::key;
    let (mut client, _) = guest();
    client.resize((320, 240));
    let reason = format!(
        "Cannot use the shared files. {} - Rules 1 setup.jsonc: unknown ID {}",
        "W".repeat(32),
        "Q".repeat(87)
    );
    client.content_error(reason.clone());
    let text = client.frame().0.texts().concat();
    assert!(text.contains(&reason), "{text:?}");
    assert!(client.scroll_metrics.overflows());
    let first = client.screen_scroll;
    key(&mut client, Key::PageDown);
    assert!(client.screen_scroll > first);
    key(&mut client, Key::PageUp);
    assert_eq!(client.screen_scroll, first);
}

#[test]
fn no_fetch_on_an_invite_or_an_old_press_and_no_seat_on_timeout() {
    let (mut c, w) = guest();
    let z = vec![2; CHUNK_BYTES as usize + 1];
    let offer = single(Scripts::default(), &z);
    c.pointer_down(Button::Left, Point::new(500, 400));
    preview(&w, &offer);
    assert!(c.background_pump(10));
    let _ = c.frame();
    let r = c.net_targets.rect_of(&NetHit::Accept).unwrap();
    c.pointer_up(Button::Left, r.centre(), Modifiers::default());
    c.key(Key::Enter, true);
    c.key(Key::Enter, false);
    assert!(take_sent(&w).0.is_empty());
    press_net(&mut c, NetHit::Accept);
    assert!(matches!(
        take_sent(&w).0.as_slice(),
        [ToRelay::Fetch { .. }]
    ));
    let _ = c.frame();
    tell(&w, &chunk(&offer, z[..CHUNK_BYTES as usize].to_vec()));
    assert!(c.background_pump(250));
    assert!(matches!(c.sharing_stage(), Some(Stage::Receiving(99))));
    assert!(!c.background_pump(251));
    c.update(30_250);
    failed(&c);
    assert!(c.net_status.0.contains("stopped"));
    assert!(take_sent(&w).0.is_empty());
}

#[test]
fn interrupted_sharing_drops_the_press_even_if_multiplayer_has_redrawn() {
    use crate::game::client::touch::Phase;
    use glasnost_net::lobby::Refusal;

    for downloading in [false, true] {
        for drawn in [true, false] {
            for touch in [false, true] {
                let (mut c, w) = guest();
                let offer = example().0;
                if downloading {
                    consent(&mut c, &w, &offer);
                } else {
                    preview(&w, &offer);
                    c.update(100);
                }
                let _ = c.frame();
                // Either the form's Host button or the old dialog's Back
                // target could take the release, depending on redraw timing.
                let at = if drawn {
                    let (_, form) = c.netform.view(c.ui_size(), "", false, false, None);
                    form.rect_of(&NetHit::HostBrowser).unwrap().centre()
                } else {
                    c.net_targets.rect_of(&NetHit::Back).unwrap().centre()
                };
                let mods = Modifiers::default();
                if touch {
                    c.touch(Phase::Start, 1, at, 160, mods);
                    assert!(c.touches.active());
                } else {
                    c.pointer_down(Button::Left, at);
                }
                match (downloading, touch) {
                    (false, false) => w.borrow_mut().closed = Some("gone".into()),
                    (false, true) => w.borrow_mut().cancelled = true,
                    (true, false) => tell(&w, &FromRelay::Refused(Refusal::NoRoom)),
                    (true, true) => tell(&w, &FromRelay::Closing("gone".into())),
                }
                assert!(c.background_pump(170));
                if drawn {
                    let _ = c.frame();
                    assert_eq!(c.net_targets.hit(at), Some(NetHit::HostBrowser));
                }
                if touch {
                    c.touch(Phase::End, 1, at, 180, mods);
                } else {
                    c.pointer_up(Button::Left, at, mods);
                }
                assert_eq!(c.shell.screen, Screen::Multiplayer);
                assert!(c.net.is_none());
                press_net(&mut c, NetHit::HostBrowser);
                assert!(matches!(
                    take_sent(&last_wire()).0.as_slice(),
                    [ToRelay::Create { .. }]
                ));
            }
        }
    }
}

fn contact(c: &mut Client, touch: bool, down: bool, p: Point) {
    use crate::game::client::touch::Phase;
    let mods = Modifiers::default();
    match (touch, down) {
        (true, true) => c.touch(Phase::Start, 2, p, 200, mods),
        (true, false) => c.touch(Phase::End, 2, p, 230, mods),
        (false, true) => c.pointer_down(Button::Left, p),
        (false, false) => c.pointer_up(Button::Left, p, mods),
    }
}

fn sharing_dialog(host: bool) -> (Client, NetHit, NetHit) {
    let (offer, bytes) = example();
    let mut c = if host {
        let mut c = mounted_guest();
        c.package = ModLibrary::single(Arc::new(ModPackage::parse(&bytes).unwrap()))
            .resolve()
            .unwrap();
        c.net_menu(NetHit::Host);
        c
    } else {
        let (mut c, w) = guest();
        preview(&w, &offer);
        assert!(c.background_pump(100));
        c
    };
    c.resize((480, 208));
    if host {
        (c, NetHit::Private, NetHit::Share { layout: false })
    } else {
        (c, NetHit::Back, NetHit::Accept)
    }
}

#[test]
fn clipped_edge_cannot_authorise_a_transfer() {
    for host in [true, false] {
        for touch in [false, true] {
            let (mut c, _, choice) = sharing_dialog(host);
            c.resize((360, 165));
            let _ = c.frame();
            let button = c
                .net_targets
                .stops
                .iter()
                .find(|s| s.main == choice)
                .unwrap()
                .rect;
            let bottom = c.scroll_metrics.viewport.bottom();
            c.scroll_screen(button.y - bottom + 4);
            let _ = c.frame();
            let edge = Point::new(button.centre().x, bottom - 2);
            assert!(
                c.net_targets
                    .stops
                    .iter()
                    .any(|s| s.main == choice && s.rect.contains(edge))
            );
            contact(&mut c, touch, true, edge);
            contact(&mut c, touch, false, edge);
            assert!(c.sharing_stage().is_some(), "host={host} touch={touch}");
            assert!(c.net_targets.rect_of(&choice).is_none());
            if host {
                assert!(c.net.is_none());
            } else {
                assert!(take_sent(&last_wire()).0.is_empty());
            }

            // Keyboard navigation can still reveal the button for a fresh tap.
            c.key(Key::Tab, true);
            c.key(Key::Tab, false);
            let _ = c.frame();
            let at = c.net_targets.rect_of(&choice).unwrap().centre();
            contact(&mut c, touch, true, at);
            contact(&mut c, touch, false, at);
            let sent = take_sent(&last_wire()).0;
            assert!(matches!(
                sent.as_slice(),
                [ToRelay::Create { offer: Some(_), .. }] | [ToRelay::Fetch { .. }]
            ));
        }
    }
}

#[test]
fn sharing_requires_the_same_visible_button_at_press_and_release() {
    for host in [true, false] {
        for touch in [false, true] {
            let (mut c, negative, positive) = sharing_dialog(host);
            let _ = c.frame();
            assert!(c.scroll_metrics.overflows());
            c.scroll_screen(c.scroll_metrics.max_scroll());
            let _ = c.frame();
            let at = c.net_targets.rect_of(&negative).unwrap().centre();
            contact(&mut c, touch, true, at);
            c.wheel(1);
            let _ = c.frame();
            assert_eq!(c.net_targets.hit(at), Some(positive));
            contact(&mut c, touch, false, at);
            let stage = if host { Stage::Host } else { Stage::Offer };
            assert!(
                c.sharing_stage() == Some(stage),
                "host={host} touch={touch}"
            );

            // Reveal both labels again. Dragging between the two visible
            // choices also cannot confirm the transfer.
            c.scroll_screen(c.scroll_metrics.max_scroll());
            let _ = c.frame();
            let at = c.net_targets.rect_of(&positive).unwrap().centre();
            let from = c.net_targets.rect_of(&negative).unwrap().centre();
            contact(&mut c, touch, true, from);
            contact(&mut c, touch, false, at);
            assert!(c.sharing_stage() == Some(stage));

            // Even two pixels of drift (within the tap tolerance) can
            // cross the edge. Both endpoints must be inside the button.
            let r = c.net_targets.rect_of(&positive).unwrap();
            let inside = Point::new(r.x + 1, r.centre().y);
            let outside = Point::new(r.x - 1, r.centre().y);
            for (down, up) in [(inside, outside), (outside, inside)] {
                contact(&mut c, touch, true, down);
                contact(&mut c, touch, false, up);
                assert!(c.sharing_stage() == Some(stage));
            }
            if !touch {
                c.pointer_down(Button::Right, at);
                c.pointer_up(Button::Left, at, Modifiers::default());
                assert!(c.sharing_stage() == Some(stage));
            }
            if host {
                assert!(c.net.is_none());
            } else {
                assert!(take_sent(&last_wire()).0.is_empty());
            }
            contact(&mut c, touch, true, at);
            contact(&mut c, touch, false, at);
            let sent = take_sent(&last_wire()).0;
            if host {
                assert!(matches!(
                    sent.as_slice(),
                    [ToRelay::Create { offer: Some(_), .. }]
                ));
            } else {
                assert!(matches!(sent.as_slice(), [ToRelay::Fetch { .. }]));
            }
        }
    }
}

#[test]
fn returning_with_an_activation_key_held_cannot_accept_a_sharing_choice() {
    for host in [true, false] {
        for key in [Key::Enter, Key::Space] {
            let (mut c, _, choice) = sharing_dialog(host);
            c.resize((960, 600));
            let _ = c.frame();
            let at = c.net_targets.rect_of(&choice).unwrap().centre();
            c.key(Key::Tab, true);
            c.key(Key::Tab, false);
            assert_eq!(c.net_focus.at, Some(choice));

            // A focus change can arrive between any two input events.
            c.focus(false);
            c.focus(true);
            c.key(key, true);
            c.key(key, false);
            assert!(c.sharing_stage().is_some(), "host={host} key={key:?}");
            assert_eq!(c.net_focus.at, Some(choice));
            c.focus(false);
            assert_eq!(c.net_focus.at, None);
            c.key(Key::Tab, true);
            c.key(Key::Tab, false);
            c.key(key, true);
            c.key(key, false);
            contact(&mut c, false, true, at);
            contact(&mut c, false, false, at);
            contact(&mut c, true, true, at);
            contact(&mut c, true, false, at);
            assert_eq!(c.net_focus.at, None);
            assert!(c.sharing_stage().is_some());
            c.focus(true);
            c.key(Key::Tab, true);
            c.key(Key::Tab, false);
            assert_eq!(c.net_focus.at, Some(choice));
            // Replay can arrive after focus and even after another key.
            c.key_event(key, true, true);
            c.key_event(key, false, true);
            assert!(c.sharing_stage().is_some());
            // Hiding the mark with a mouse press must not leave the
            // affirmative control armed for an unseen key activation.
            let blank = Point::new(1, 1);
            contact(&mut c, false, true, blank);
            contact(&mut c, false, false, blank);
            assert!(!c.net_focus.shown);
            c.key(key, true);
            c.key(key, false);
            assert!(c.net_focus.shown && c.net_focus.at == Some(choice));
            if host {
                assert!(c.net.is_none());
            } else {
                assert!(take_sent(&last_wire()).0.is_empty());
            }
            c.key(key, true);
            c.key(key, false);
            let sent = take_sent(&last_wire()).0;
            if host {
                assert!(matches!(
                    sent.as_slice(),
                    [ToRelay::Create { offer: Some(_), .. }]
                ));
            } else {
                assert!(matches!(sent.as_slice(), [ToRelay::Fetch { .. }]));
            }
        }
    }
}

#[test]
fn keyboard_confirmation_first_reveals_a_choice_scrolled_offscreen() {
    for host in [true, false] {
        let (mut c, _, choice) = sharing_dialog(host);
        c.resize((360, 165));
        let _ = c.frame();
        c.key(Key::Tab, true);
        c.key(Key::Tab, false);
        let _ = c.frame();
        assert_eq!(c.net_focus.at, Some(choice));
        assert!(c.net_targets.rect_of(&choice).is_some());

        c.scroll_screen(-c.scroll_metrics.max_scroll());
        let _ = c.frame();
        assert!(c.net_targets.rect_of(&choice).is_none());
        c.key(Key::Enter, true);
        c.key(Key::Enter, false);
        assert!(c.sharing_stage().is_some());
        let _ = c.frame();
        assert_eq!(c.net_targets.rect_of(&choice).unwrap().h, 44);
        c.key(Key::Enter, true);
        c.key(Key::Enter, false);
        let sent = take_sent(&last_wire()).0;
        assert!(matches!(
            sent.as_slice(),
            [ToRelay::Create { offer: Some(_), .. }] | [ToRelay::Fetch { .. }]
        ));
    }
}

#[test]
fn no_consent_before_the_dialog_is_drawn() {
    for host in [true, false] {
        for touch in [false, true] {
            let (mut layout, _, choice) = sharing_dialog(host);
            layout.resize((960, 600));
            let _ = layout.frame();
            let at = layout.net_targets.rect_of(&choice).unwrap().centre();
            let (mut c, _, _) = sharing_dialog(host);
            c.resize((960, 600));
            assert!(c.net_targets.hit(at).is_none());
            contact(&mut c, touch, true, at);
            let _ = c.frame();
            assert_eq!(c.net_targets.hit(at), Some(choice));
            contact(&mut c, touch, false, at);
            if host {
                assert!(!c.networked());
                assert!(c.sharing_stage() == Some(Stage::Host));
            } else {
                assert!(take_sent(&last_wire()).0.is_empty());
                assert!(c.sharing_stage() == Some(Stage::Offer));
            }
        }
    }
}

#[test]
fn rejects_unsolicited_incorrect_or_unverified_data_before_loading() {
    let (o, z) = example();
    for case in 0..6 {
        let (mut c, w) = guest();
        let mut bad = z.clone();
        let mut offer = o.clone();
        if case == 0 {
            offer.mods[0].zip.len = u32::MAX;
            preview(&w, &offer);
        } else {
            if case != 1 {
                consent(&mut c, &w, &offer);
            }
            match case {
                2 => bad[0] ^= 1,
                3 => {
                    bad.pop();
                }
                4 => offer.id[0] ^= 1,
                5 => bad.push(0),
                _ => {}
            }
            tell(&w, &chunk(&offer, bad));
        }
        c.update(200);
        failed(&c);
        assert!(take_sent(&w).0.is_empty());
    }
}

#[test]
fn parse_failure_misleading_script_notice_and_changed_preview_never_join() {
    let (o, z) = example();
    for (scripts, bytes) in [
        (o.mods[0].scripts, b"broken zip".to_vec()),
        (Scripts::default(), z.clone()),
        (o.mods[0].scripts, z),
    ] {
        let (mut c, w) = guest();
        let mut offer = single(scripts, &bytes);
        consent(&mut c, &w, &offer);
        tell(&w, &chunk(&offer, bytes));
        c.update(250);
        finish(&mut c);
        if offer.id == o.id {
            assert!(matches!(take_sent(&w).0.as_slice(), [ToRelay::Peek { .. }]));
            offer.id[0] ^= 1;
            preview(&w, &offer);
            c.update(300);
        }
        failed(&c);
        assert!(take_sent(&w).0.is_empty());
    }
}

#[test]
fn a_cancelled_loader_cannot_install_or_join_even_during_another_acceptance() {
    let (o, z) = example();
    let (mut c, w) = guest();
    consent(&mut c, &w, &o);
    tell(&w, &chunk(&o, z.clone()));
    c.update(200);
    let late = pollster::block_on(run_job(c.job.take().unwrap()));
    press_net(&mut c, NetHit::Back);
    assert!(!c.networked());
    c.net_menu(NetHit::JoinBrowser);
    let w = last_wire();
    let _ = c.frame();
    consent(&mut c, &w, &o);
    tell(&w, &chunk(&o, z));
    c.update(200);
    let current = c.job.take().unwrap();
    c.done(late);
    assert!(c.preparing_content() && c.active_mod().is_none());
    assert!(take_sent(&w).0.is_empty());
    c.done(pollster::block_on(run_job(current)));
    finish(&mut c);
    assert!(matches!(take_sent(&w).0.as_slice(), [ToRelay::Peek { .. }]));
    preview(&w, &o);
    c.update(250);
    assert!(
        matches!(take_sent(&w).0.as_slice(), [ToRelay::Join {content:Some(id), ..}] if id == &o.id)
    );
    let mut v = room_view(&["A", "B"], 1);
    v.content = None;
    tell(&w, &FromRelay::Room(v));
    c.update(300);
    failed(&c);
}

#[test]
fn a_false_start_count_is_blocked_before_loading_the_game() {
    let mut c = scripted_client("Ann");
    c.shell.screen = Screen::Multiplayer;
    c.net_menu(NetHit::Host);
    let w = last_wire();
    tell(&w, &FromRelay::Room(room_view(&["Ann"], 0)));
    let mut b = begins(&["Ann"], 5).remove(0);
    b.map.starts = 2;
    tell(&w, &FromRelay::Begin(b));
    c.update(0);
    failed(&c);
    assert!(c.net_status.0.contains("starting positions"));
}

#[test]
fn reconnect_cannot_skip_the_pinned_package_or_swap_it() {
    let (o, _) = example();
    for skip in [false, true] {
        let mut c = scripted_client("Ann");
        let mut saved = rejoin_entry(0);
        saved.content = Some(o.id);
        c.settings.rejoin = Some(saved.clone());
        c.shell.screen = Screen::Multiplayer;
        c.net_menu(NetHit::Reconnect);
        let w = last_wire();
        assert!(matches!(take_sent(&w).0.as_slice(), [ToRelay::Peek { .. }]));
        if skip {
            let b = begins(&["Ann"], 5).remove(0);
            tell(&w, &FromRelay::Rejoined(b));
        } else {
            let mut info = ready_room(&["Ann"]).0.info();
            info.playing = true;
            info.offer = Some(Offer {
                id: [3; 32],
                ..o.clone()
            });
            tell(&w, &FromRelay::Info(info));
        }
        c.update(50);
        failed(&c);
        assert!(take_sent(&w).0.is_empty());
        assert_eq!(c.settings.rejoin, Some(saved));
    }
}

#[test]
fn a_stall_after_verification_still_allows_retry() {
    let (o, z) = example();
    let (mut c, w) = guest();
    consent(&mut c, &w, &o);
    tell(&w, &chunk(&o, z));
    c.update(200);
    finish(&mut c);
    assert!(matches!(take_sent(&w).0.as_slice(), [ToRelay::Peek { .. }]));
    c.update(30_200);
    failed(&c);
    assert!(c.net_status.0.contains("stopped"));
}

#[test]
fn keyboard_reveals_offscreen_consent_controls_on_short_screens() {
    let (mut c, w) = guest();
    c.resize((480, 208));
    preview(&w, &example().0);
    c.update(1);
    let _ = c.frame();
    assert!(c.scroll_metrics.overflows());
    assert!(c.net_targets.rect_of(&NetHit::Back).is_none());
    for hit in [NetHit::Accept, NetHit::Back] {
        c.key(Key::Tab, true);
        c.key(Key::Tab, false);
        let _ = c.frame();
        assert_eq!(c.net_focus.target(&c.net_targets), Some(hit));
        let rect = c.net_targets.rect_of(&hit).unwrap();
        assert_eq!(rect.h, 44);
        assert!(c.scroll_metrics.viewport.contains(rect.centre()));
    }
    c.key(Key::Enter, true);
    c.key(Key::Enter, false);
    assert!(!c.networked());
    assert!(take_sent(&w).0.is_empty());
}

fn awaiting_refresh(reconnect: bool) -> (Client, Shared, glasnost_net::lobby::RoomInfo, Begin) {
    let (o, z) = example();
    let b = begins(&["A", "B"], 5).remove(1);
    let mut playing = ready_room(&["A", "B"]).0.info();
    playing.offer = Some(o.clone());
    playing.playing = true;
    let (mut c, w) = if reconnect {
        let mut c = mounted_guest();
        let mut saved = rejoin_entry(1);
        saved.content = Some(o.id);
        saved.ticket = b.ticket;
        c.settings.rejoin = Some(saved);
        c.net_menu(NetHit::Reconnect);
        let w = last_wire();
        assert!(matches!(take_sent(&w).0.as_slice(), [ToRelay::Peek { .. }]));
        tell(&w, &FromRelay::Info(playing.clone()));
        c.update(100);
        assert!(matches!(
            take_sent(&w).0.as_slice(),
            [ToRelay::Fetch {
                resume: Some((1, _)),
                ..
            }]
        ));
        (c, w)
    } else {
        let (mut c, w) = guest();
        consent(&mut c, &w, &o);
        (c, w)
    };
    tell(&w, &chunk(&o, z));
    c.update(200);
    run_start(&mut c);
    assert!(matches!(take_sent(&w).0.as_slice(), [ToRelay::Peek { .. }]));
    (c, w, playing, b)
}

fn staged_game(reconnect: bool) -> (Client, Shared, glasnost_net::lobby::RoomView, Begin) {
    let (mut c, w, mut playing, mut b) = awaiting_refresh(reconnect);
    let o = playing.offer.clone().unwrap();
    if reconnect {
        playing
            .rules_hash
            .clone_from(&c.install.as_ref().unwrap().rules_hash);
        tell(&w, &FromRelay::Info(playing));
    } else {
        preview(&w, &o);
    }
    c.update(250);
    let sent = take_sent(&w).0;
    let rules_hash = match sent.as_slice() {
        [ToRelay::Join { rules_hash, .. }] if !reconnect => rules_hash,
        [ToRelay::Rejoin { rules_hash, .. }] if reconnect => rules_hash,
        _ => panic!("no verified join"),
    };
    let mut v = room_view(&["A", "B"], 1);
    v.content = Some(o.id);
    v.rules_hash.clone_from(rules_hash);
    let i = c.install.as_ref().unwrap();
    v.offered = Offered::from(&i.setup);
    v.map.hash.clone_from(&i.map_hashes[0]);
    v.map.starts = i.maps[0].1.starts;
    b.content = v.content;
    b.map = v.map.clone();
    b.rules_hash.clone_from(rules_hash);
    // This fixture has two starts. Keep both people and close the AI row.
    v.setup.slots[2].kind = SlotKind::Closed;
    b.setup = v.setup.clone();
    b.setup.resolve_colours(b.seed);
    b.slots.truncate(2);
    b.names.truncate(2);
    b.rows.truncate(2);
    (c, w, v, b)
}

#[test]
fn a_shared_room_cannot_substitute_other_setup_defaults() {
    let (mut c, w, mut view, _) = staged_game(false);
    view.offered.default_units += 1;
    tell(&w, &FromRelay::Room(view));
    c.update(300);
    failed(&c);
    assert!(c.net_status.0.contains("differs"));
}

#[test]
fn shared_start_cannot_reassign_the_guests_seat() {
    let (mut c, w, v, mut b) = staged_game(false);
    b.you ^= 1;
    tell(&w, &FromRelay::Room(v));
    tell(&w, &FromRelay::Begin(b));
    c.update(300);
    failed(&c);
    assert!(c.net_status.0.contains("slot"), "{:?}", c.net_status);
}

#[test]
fn shared_start_refuses_swapped_human_houses_before_play() {
    for reconnect in [false, true] {
        let (mut c, w, v, mut b) = staged_game(reconnect);
        assert_eq!(b.slots.len(), 2);
        b.slots.swap(0, 1);
        if reconnect {
            tell(&w, &FromRelay::Rejoined(b));
        } else {
            tell(&w, &FromRelay::Room(v));
            tell(&w, &FromRelay::Begin(b));
        }
        c.update(300);
        run_start(&mut c);
        failed(&c);
        assert!(c.net_status.0.contains("slot table"), "{:?}", c.net_status);
    }
}

#[test]
fn a_link_lost_while_loading_a_shared_map_cannot_commit_the_late_result() {
    let (mut c, w, v, b) = staged_game(false);
    let before = c.status.clone();
    tell(&w, &FromRelay::Room(v));
    tell(&w, &FromRelay::Begin(b));
    c.update(300);
    assert!(
        matches!(c.job, Some(Job::Start { .. })),
        "{:?}",
        c.net_status
    );
    assert!(c.vfs.is_some(), "the local install is still available");
    w.borrow_mut().closed = Some("host left".into());
    c.update(350);
    assert!(!c.networked());
    run_start(&mut c);
    failed(&c);
    assert_eq!(c.status, before);
    assert!(c.settings.rejoin.is_none());
    assert!(c.palettes.is_none());
    assert!(c.room_start.is_none());
}

/// spec: S-0412 claim 15. Three people occupy rows 1, 2 and 4. The
/// three-start map would still evict the last person from their row.
#[test]
fn map_arrows_skip_maps_that_would_remove_an_occupied_row() {
    let (mut c, w, mut v, _) = staged_game(false);
    let mut group = room_view(&["A", "B", "C"], 1);
    group.members[2].row = 3;
    group.setup.slots.swap(2, 3);
    v.setup = group.setup;
    v.members = group.members;
    v.host = v.you;
    let i = c.install.as_mut().unwrap();
    i.maps = vec![i.maps[0].clone(); 4];
    i.map_hashes = ["north", "small", "south", "medium"]
        .map(String::from)
        .to_vec();
    for ((_, map), starts) in i.maps.iter_mut().zip([4, 2, 4, 3]) {
        map.starts = starts;
    }
    v.map.hash = "north".into();
    v.map.starts = 4;
    tell(&w, &FromRelay::Room(v));
    c.update(300);
    for step in [1, -1] {
        c.room_press(SetupHit::Map(step));
        let sent = take_sent(&w).0;
        assert!(
            matches!(sent.as_slice(), [ToRelay::Edit(Edit::Map(m))] if m.hash == "south"),
            "{sent:?}"
        );
    }

    // If only the current map fits, no repeated Edit should unready the room.
    c.install.as_mut().unwrap().maps[2].1.starts = 3;
    c.room_press(SetupHit::Map(1));
    assert!(take_sent(&w).0.is_empty());
}

#[test]
fn an_old_browser_room_reports_the_version_before_consent() {
    let (mut c, w) = guest();
    let mut bytes = lobby_wire::encode(&FromRelay::Info(ready_room(&["A"]).0.info()));
    bytes[2] -= 1;
    w.borrow_mut().inbox.push_back(bytes);
    c.update(50);
    failed(&c);
    assert!(
        c.net_status.0.contains("version") && c.net_status.0.contains("refresh"),
        "{:?}",
        c.net_status
    );
    assert!(take_sent(&w).0.is_empty());
}

#[test]
fn a_surrender_during_the_download_removes_the_reconnect_option() {
    let (o, _) = example();
    let mut c = mounted_guest();
    let mut saved = rejoin_entry(1);
    saved.content = Some(o.id);
    c.settings.rejoin = Some(saved);
    c.net_menu(NetHit::Reconnect);
    let w = last_wire();
    take_sent(&w);
    let mut playing = ready_room(&["A", "B"]).0.info();
    playing.offer = Some(o);
    playing.playing = true;
    tell(&w, &FromRelay::Info(playing));
    c.update(100);
    assert!(matches!(
        take_sent(&w).0.as_slice(),
        [ToRelay::Fetch { .. }]
    ));
    tell(
        &w,
        &FromRelay::Refused(glasnost_net::lobby::Refusal::Surrendered),
    );
    c.update(120);
    failed(&c);
    assert!(c.settings.rejoin.is_none());
    assert!(c.net_status.0.contains("surrendered"));
}

#[test]
fn reconnect_does_not_cache_a_broken_or_mislabelled_zip() {
    // Even when the bytes match the ticket, both ZIP parsing and the
    // comparison of declared scripts have to succeed before a retry.
    let (_, zip) = example(); // Contains a Lua opponent.
    for bytes in [b"invalid".to_vec(), zip] {
        let o = single(Scripts::default(), &bytes);
        let mut c = mounted_guest();
        let mut saved = rejoin_entry(1);
        saved.content = Some(o.id);
        c.settings.rejoin = Some(saved);
        c.net_menu(NetHit::Reconnect);
        let w = last_wire();
        take_sent(&w);
        let mut playing = ready_room(&["A", "B"]).0.info();
        playing.offer = Some(o.clone());
        playing.playing = true;
        tell(&w, &FromRelay::Info(playing));
        c.update(100);
        assert!(matches!(
            take_sent(&w).0.as_slice(),
            [ToRelay::Fetch { .. }]
        ));
        tell(&w, &chunk(&o, bytes));
        c.update(200);
        finish(&mut c);
        failed(&c);
        assert!(take_sent(&w).0.is_empty());
        assert!(c.rejoin_content.is_none());
    }
}

#[test]
fn interrupted_refresh_reuses_the_verified_download() {
    let (mut c, w, playing, _) = awaiting_refresh(true);
    let saved = c.settings.rejoin.clone().unwrap();
    w.borrow_mut().closed = Some("lost connection".into());
    c.update(250);
    failed(&c);
    assert_eq!(c.settings.rejoin.as_ref(), Some(&saved));

    c.net_menu(NetHit::Reconnect);
    let retry = last_wire();
    assert!(matches!(
        take_sent(&retry).0.as_slice(),
        [ToRelay::Peek { .. }]
    ));
    tell(&retry, &FromRelay::Info(playing));
    c.update(300);
    run_start(&mut c);
    assert!(
        matches!(take_sent(&retry).0.as_slice(), [ToRelay::Peek { .. }]),
        "restarting a verified download can exhaust the reconnect grace period"
    );
}

#[test]
fn retrying_a_busy_rejoin_reuses_the_verified_download() {
    use glasnost_net::lobby::Refusal;

    // This cold client has finished its Fetch and asked to rejoin. A
    // different returning player is already receiving the game snapshot.
    let (mut c, w, _, _) = staged_game(true);
    let saved = c.settings.rejoin.clone().unwrap();
    tell(&w, &FromRelay::Refused(Refusal::Rejoining));
    c.update(300);
    failed(&c);
    assert_eq!(c.settings.rejoin.as_ref(), Some(&saved));

    c.net_menu(NetHit::Reconnect);
    let retry = last_wire();
    assert!(matches!(
        take_sent(&retry).0.as_slice(),
        [ToRelay::Peek { .. }]
    ));
    let mut playing = ready_room(&["A", "B"]).0.info();
    playing.offer = Some(example().0);
    playing.playing = true;
    playing
        .rules_hash
        .clone_from(&c.install.as_ref().unwrap().rules_hash);
    tell(&retry, &FromRelay::Info(playing.clone()));
    c.update(400);
    run_start(&mut c);
    // Refresh the preview after staging the pinned files, without a Fetch.
    assert!(matches!(
        take_sent(&retry).0.as_slice(),
        [ToRelay::Peek { .. }]
    ));
    tell(&retry, &FromRelay::Info(playing));
    c.update(500);
    assert!(matches!(take_sent(&retry).0.as_slice(),
        [ToRelay::Rejoin {content, ticket, ..}] if *content == saved.content && *ticket == saved.ticket));

    tell(&retry, &FromRelay::Refused(Refusal::Surrendered));
    c.update(600);
    failed(&c);
    assert!(c.settings.rejoin.is_none() && c.rejoin_content.is_none());
}

#[test]
fn no_prefix_can_join_if_a_later_zip_or_its_claims_are_wrong() {
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Case {
        InvalidZip,
        WrongName,
        WrongScriptCount,
        CorruptBytes,
        SwappedBytes,
        ReorderedPreview,
    }
    use Case::*;

    let (one, a) = example();
    let b = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Dusk","scripts":[{"file":"game.lua","every":1}]}"#,
        ),
        ("game.lua", b"memory.n = 1"),
    ]);
    for case in [
        InvalidZip,
        WrongName,
        WrongScriptCount,
        CorruptBytes,
        SwappedBytes,
        ReorderedPreview,
    ] {
        let (mut c, w) = guest();
        let second = if case == InvalidZip {
            b"incomplete".as_slice()
        } else {
            b.as_slice()
        };
        let mut mods = one.mods.clone();
        mods.push(ModInfo {
            name: if case == WrongName {
                "Other".into()
            } else {
                "Dusk".into()
            },
            scripts: Scripts {
                gameplay: if case == WrongScriptCount { 2 } else { 1 },
                ..Default::default()
            },
            zip: FileInfo::of(second),
        });
        let mut bytes = [a.as_slice(), second].concat();
        if case == CorruptBytes {
            bytes[a.len()] ^= 1;
        }
        if case == SwappedBytes {
            bytes.rotate_left(a.len());
        }
        let offer = Offer::new(mods.clone(), None).unwrap();
        consent(&mut c, &w, &offer);
        tell(&w, &chunk(&offer, bytes));
        c.update(200);
        run_start(&mut c);
        if case == ReorderedPreview {
            // The refreshed preview has a new valid ID, but the reverse order.
            assert!(matches!(take_sent(&w).0.as_slice(), [ToRelay::Peek { .. }]));
            mods.reverse();
            preview(&w, &Offer::new(mods, None).unwrap());
            c.update(300);
        } else if matches!(case, InvalidZip | WrongName | WrongScriptCount) {
            assert!(
                c.net_status.0.contains("ZIP 2"),
                "{case:?}: {:?}",
                c.net_status
            );
        }
        failed(&c);
        assert!(
            c.rejoin_content.is_none() && take_sent(&w).0.is_empty(),
            "{case:?}"
        );
    }
}

#[test]
fn a_cancel_between_import_and_private_preparation_invalidates_both_tickets() {
    let (offer, bytes) = example();
    let (mut c, w) = guest();
    consent(&mut c, &w, &offer);
    tell(&w, &chunk(&offer, bytes));
    c.update(200);
    let imported = pollster::block_on(Box::pin(run_job(c.job.take().unwrap())));
    assert!(matches!(imported, Done::Imported(_)));
    c.done(imported);
    let job = c.job.take().unwrap();
    assert!(matches!(job, Job::Mod { .. }));
    press_net(&mut c, NetHit::Back);
    let reply = pollster::block_on(Box::pin(run_job(job)));
    assert!(matches!(&reply, Done::Mod { menu: Err(why), .. } if why.contains("cancelled")));
    c.done(reply);
    assert!(!c.networked());
    assert!(take_sent(&w).0.is_empty());
    assert!(c.install.is_some() && c.active_mod().is_none());
}

#[test]
fn reconnect_preserves_rejoin_content_on_target_game_mismatch_while_join_rejects() {
    let free_zip = zip(&[
        (
            "mod.json",
            br#"{"schema":1,"name":"Dawn","target_game":"free","ai":"bot.lua"}"#,
        ),
        ("bot.lua", b"memory.decisions = (memory.decisions or 0) + 1"),
    ]);
    let offer = single(
        Scripts {
            ai: true,
            ..Default::default()
        },
        &free_zip,
    );

    // 1. Cold rejoin on mismatched install (mounted_guest is classified as Yuri's Revenge):
    // must construct Shared, preserve `rejoin_content`, and instruct the player to restore the folder.
    let mut c = mounted_guest();
    let mut saved = rejoin_entry(1);
    saved.content = Some(offer.id);
    c.settings.rejoin = Some(saved.clone());
    c.net_menu(NetHit::Reconnect);
    let w = last_wire();
    take_sent(&w);
    let mut playing = ready_room(&["A", "B"]).0.info();
    playing.offer = Some(offer.clone());
    playing.playing = true;
    tell(&w, &FromRelay::Info(playing.clone()));
    c.update(100);
    assert!(matches!(
        take_sent(&w).0.as_slice(),
        [ToRelay::Fetch {
            resume: Some((1, _)),
            ..
        }]
    ));
    tell(&w, &chunk(&offer, free_zip.clone()));
    c.update(200);
    run_start(&mut c);
    failed(&c);
    assert!(
        c.net_status
            .0
            .contains("Restore the original game folder and reconnect.")
            && c.net_status
                .0
                .contains("Dawn targets Free Pack, not Yuri's Revenge."),
        "{:?}",
        c.net_status
    );
    assert!(c.rejoin_content.is_some());
    assert!(take_sent(&w).0.is_empty());

    // 2. Warm rejoin using cached `rejoin_content` while still on the mismatched install:
    // skips Fetch, still preserves `rejoin_content`, and reports the same restore message.
    c.settings.rejoin = Some(saved);
    c.net_menu(NetHit::Reconnect);
    let w2 = last_wire();
    take_sent(&w2);
    tell(&w2, &FromRelay::Info(playing));
    c.update(300);
    assert!(take_sent(&w2).0.is_empty(), "warm rejoin must not re-fetch");
    run_start(&mut c);
    failed(&c);
    assert!(
        c.net_status
            .0
            .contains("Restore the original game folder and reconnect.")
            && c.net_status
                .0
                .contains("Dawn targets Free Pack, not Yuri's Revenge."),
        "{:?}",
        c.net_status
    );
    assert!(c.rejoin_content.is_some());

    // 3. Normal room Join on mismatched install rejects cleanly without caching `rejoin_content`.
    let (mut g, wg) = guest();
    consent(&mut g, &wg, &offer);
    tell(&wg, &chunk(&offer, free_zip));
    g.update(200);
    run_start(&mut g);
    failed(&g);
    assert!(
        g.net_status.0.contains("Cannot use the shared files.")
            && g.net_status
                .0
                .contains("Dawn targets Free Pack, not Yuri's Revenge."),
        "{:?}",
        g.net_status
    );
    assert!(g.rejoin_content.is_none());
}

#[path = "client_option_tests.rs"]
mod options;
